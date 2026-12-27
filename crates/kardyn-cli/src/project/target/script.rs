//! Inspect actual runtime expressions in the same TypeScript grammar as the engine.
//! Source spans refer to the player's file, before type stripping or code generation.
use super::{Diagnostic, Severity, script_rule};
use anyhow::Result;
use std::path::Path;
use swc_common::{FileName, SourceMap, Span, Spanned};
use swc_ecma_ast::*;
use swc_ecma_parser::{Syntax, parse_file_as_module};
use swc_ecma_visit::{Visit, VisitWith};

pub(super) fn check_web_script(
    path: &Path,
    name: &str,
    source: &str,
    out: &mut Vec<Diagnostic>,
) -> Result<()> {
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Real(path.to_owned()).into(), source.to_owned());
    let syntax = if path.extension().is_some_and(|ext| ext == "js") {
        Syntax::Es(Default::default())
    } else {
        Syntax::Typescript(Default::default())
    };
    let module = parse_file_as_module(&file, syntax, EsVersion::EsNext, None, &mut vec![])
        .map_err(|error| anyhow::anyhow!("cannot analyze {name}: {}", error.kind().msg()))?;
    module.visit_with(&mut Checker {
        map: &map,
        name,
        out,
        guards: Vec::new(),
        worlds: vec!["w".into(), "world".into()],
    });
    Ok(())
}

type Guard = (String, String);

struct Checker<'a> {
    map: &'a SourceMap,
    name: &'a str,
    out: &'a mut Vec<Diagnostic>,
    guards: Vec<Guard>,
    worlds: Vec<String>,
}

fn static_key(expr: &Expr) -> Option<&str> {
    match expr.unwrap_parens() {
        Expr::Lit(Lit::Str(key)) => key.value.as_str(),
        Expr::Tpl(t) if t.exprs.is_empty() => t.quasis.first()?.cooked.as_ref()?.as_str(),
        _ => None,
    }
}

fn key(member: &MemberExpr) -> Option<&str> {
    match &member.prop {
        MemberProp::Ident(id) => Some(&id.sym),
        MemberProp::Computed(prop) => static_key(&prop.expr),
        MemberProp::PrivateName(_) => None,
    }
}

fn member_of(expr: &Expr) -> Option<&MemberExpr> {
    match expr.unwrap_parens() {
        Expr::Member(m) => Some(m),
        Expr::OptChain(chain) => match &*chain.base {
            OptChainBase::Member(m) => Some(m),
            _ => None,
        },
        _ => None,
    }
}

// A positive typeof check in an AND chain protects the true branch. A
// negative check in an OR chain protects the false branch. Don't infer
// availability from another object or the opposite branch.
fn guards(expr: &Expr, truth: bool, found: &mut Vec<Guard>) {
    let Expr::Bin(bin) = expr.unwrap_parens() else {
        return;
    };
    match bin.op {
        BinaryOp::LogicalAnd if truth => (),
        BinaryOp::LogicalOr if !truth => (),
        BinaryOp::EqEq | BinaryOp::EqEqEq | BinaryOp::NotEq | BinaryOp::NotEqEq => {
            let positive = matches!(bin.op, BinaryOp::EqEq | BinaryOp::EqEqEq) == truth;
            for (test, value) in [(&bin.left, &bin.right), (&bin.right, &bin.left)] {
                if let Expr::Unary(u) = test.unwrap_parens()
                    && u.op == UnaryOp::TypeOf
                    && let Some(member) = member_of(&u.arg)
                    && let Some(method) = key(member)
                    && let Expr::Ident(id) = member.obj.unwrap_parens()
                    && static_key(value) == Some(if positive { "function" } else { "undefined" })
                {
                    found.push((id.sym.to_string(), method.to_owned()));
                }
            }
            return;
        }
        _ => return,
    }
    guards(&bin.left, truth, found);
    guards(&bin.right, truth, found);
}

impl Checker<'_> {
    fn receiver(&self, expr: &Expr) -> bool {
        match expr.unwrap_parens() {
            Expr::Ident(id) => self
                .worlds
                .iter()
                .any(|name| name.as_str() == id.sym.as_ref()),
            Expr::TsAs(cast) => self.receiver(&cast.expr),
            Expr::TsNonNull(n) => self.receiver(&n.expr),
            _ => false,
        }
    }

    fn check(&mut self, method: &str, span: Span, receiver: Option<&str>) {
        let Some(rule) = script_rule(method) else {
            return;
        };
        if self
            .guards
            .iter()
            .any(|(id, name)| Some(id.as_str()) == receiver && name == method)
        {
            return;
        }
        let loc = self.map.lookup_char_pos(span.lo);
        self.out.push(Diagnostic {
            file: self.name.to_owned(),
            line: Some(loc.line),
            column: Some(loc.col.0 + 1),
            capability: rule.capability,
            severity: Severity::Error,
            location: None,
            symbol: rule.symbol.into(),
            message: rule.message.into(),
            help: rule.help.into(),
        });
    }

    fn branch(&mut self, test: &Expr, truth: bool, body: &impl VisitWith<Self>) {
        let size = self.guards.len();
        guards(test, truth, &mut self.guards);
        body.visit_with(self);
        self.guards.truncate(size);
    }
}

impl Visit for Checker<'_> {
    // Keep ordinary objects with methods such as setTrail out of the report.
    // Recognize named lifecycle parameters, WorldApi annotations and simple aliases.
    fn visit_fn_decl(&mut self, decl: &FnDecl) {
        let size = self.worlds.len();
        if matches!(
            decl.ident.sym.as_ref(),
            "onInit" | "onFixedUpdate" | "onAfterFixedUpdate" | "onCollision"
        ) && let Some(Param {
            pat: Pat::Ident(id),
            ..
        }) = decl.function.params.first()
        {
            self.worlds.push(id.sym.to_string());
        }
        decl.function.visit_with(self);
        self.worlds.truncate(size);
    }

    fn visit_function(&mut self, func: &Function) {
        let size = self.worlds.len();
        func.visit_children_with(self);
        self.worlds.truncate(size);
    }

    fn visit_arrow_expr(&mut self, func: &ArrowExpr) {
        let size = self.worlds.len();
        func.visit_children_with(self);
        self.worlds.truncate(size);
    }

    fn visit_binding_ident(&mut self, id: &BindingIdent) {
        if let Some(ann) = &id.type_ann
            && let TsType::TsTypeRef(ty) = &*ann.type_ann
            && let TsEntityName::Ident(name) = &ty.type_name
            && name.sym == "WorldApi"
        {
            self.worlds.push(id.sym.to_string());
        }
    }

    fn visit_var_declarator(&mut self, decl: &VarDeclarator) {
        if let Some(init) = &decl.init
            && self.receiver(init)
        {
            match &decl.name {
                Pat::Ident(id) => self.worlds.push(id.sym.to_string()),
                Pat::Object(obj) => {
                    for prop in &obj.props {
                        let name = match prop {
                            ObjectPatProp::Assign(a) => Some(a.key.sym.as_ref()),
                            ObjectPatProp::KeyValue(kv) => match &kv.key {
                                PropName::Ident(id) => Some(id.sym.as_ref()),
                                PropName::Str(s) => s.value.as_str(),
                                PropName::Computed(k) => static_key(&k.expr),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(name) = name {
                            self.check(name, prop.span(), None);
                        }
                    }
                }
                _ => (),
            }
        }
        decl.visit_children_with(self);
    }

    fn visit_ts_type(&mut self, _: &TsType) {}

    fn visit_stmts(&mut self, stmts: &[Stmt]) {
        let size = self.guards.len();
        let names = self.worlds.len();
        for stmt in stmts {
            stmt.visit_with(self);
            if let Stmt::If(i) = stmt {
                let last = match &*i.cons {
                    Stmt::Block(b) => b.stmts.last(),
                    other => Some(other),
                };
                if matches!(last, Some(Stmt::Return(_) | Stmt::Throw(_))) {
                    guards(&i.test, false, &mut self.guards);
                }
            }
        }
        self.guards.truncate(size);
        self.worlds.truncate(names);
    }

    fn visit_if_stmt(&mut self, stmt: &IfStmt) {
        stmt.test.visit_with(self);
        self.branch(&stmt.test, true, &stmt.cons);
        self.branch(&stmt.test, false, &stmt.alt);
    }

    fn visit_cond_expr(&mut self, expr: &CondExpr) {
        expr.test.visit_with(self);
        self.branch(&expr.test, true, &expr.cons);
        self.branch(&expr.test, false, &expr.alt);
    }

    fn visit_bin_expr(&mut self, expr: &BinExpr) {
        expr.left.visit_with(self);
        match expr.op {
            BinaryOp::LogicalAnd => self.branch(&expr.left, true, &expr.right),
            BinaryOp::LogicalOr => self.branch(&expr.left, false, &expr.right),
            _ => expr.right.visit_with(self),
        }
    }

    fn visit_unary_expr(&mut self, expr: &UnaryExpr) {
        if expr.op == UnaryOp::TypeOf
            && let Some(member) = member_of(&expr.arg)
        {
            member.visit_children_with(self);
        } else {
            expr.visit_children_with(self);
        }
    }

    fn visit_opt_chain_expr(&mut self, expr: &OptChainExpr) {
        if expr.optional
            && let OptChainBase::Call(call) = &*expr.base
            && let Some(member) = member_of(&call.callee)
        {
            member.visit_children_with(self);
            call.args.visit_with(self);
        } else {
            expr.visit_children_with(self);
        }
    }

    fn visit_member_expr(&mut self, member: &MemberExpr) {
        member.visit_children_with(self);
        if self.receiver(&member.obj)
            && let Some(method) = key(member)
        {
            let receiver = member
                .obj
                .unwrap_parens()
                .as_ident()
                .map(|id| id.sym.as_ref());
            self.check(method, member.prop.span(), receiver);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect(source: &str) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        check_web_script(Path::new("player.ts"), "player.ts", source, &mut out).unwrap();
        out
    }

    #[test]
    fn web_support_matches_browser_player() {
        let hits = inspect(
            r#"export function onInit(api: WorldApi) {
            api.moveThirdPerson("player", {});
            api.orbitCamera("player", {});
            api.setIK("actor", []);
            api.setAudioAuxEffect(null);
            api.setTrail("player", null);
            api.setEmitter("player", null);
            api.setPostProcess({});
        }"#,
        );
        assert_eq!(
            hits.iter().map(|h| h.line.unwrap()).collect::<Vec<_>>(),
            [6, 7, 8]
        );
    }

    #[test]
    fn checks_typed_parameters_and_aliases_without_matching_unrelated_objects() {
        let hits = inspect(
            r#"function draw(ctx: WorldApi) {
            const other = {setTrail() {}};
            other.setTrail();
            const {setTrail} = other;
            const graphics = ctx;
            graphics["setTrail"]("box", null);
            const {setEmitter: emit} = ctx;
            const text = `${ctx.setPostProcess({})}`;
        }"#,
        );
        assert_eq!(
            hits.iter().map(|h| h.line.unwrap()).collect::<Vec<_>>(),
            [6, 7, 8]
        );
    }

    #[test]
    fn tracks_guard_scope_and_checks_optional_call_arguments() {
        let hits = inspect(
            r#"function draw(w: WorldApi) {
            if (typeof w.setEmitter === "function") w.setEmitter("a", null);
            if (typeof w.setEmitter === "function" || debug) w.setEmitter("a", null);
            w.setTrail?.("box", w.setEmitter("a", null));
            if (typeof w.setPostProcess !== "function") return;
            w.setPostProcess({});
            w.setEmitter("box", null);
        }"#,
        );
        assert_eq!(
            hits.iter().map(|h| h.line.unwrap()).collect::<Vec<_>>(),
            [3, 4, 7]
        );
    }
}
