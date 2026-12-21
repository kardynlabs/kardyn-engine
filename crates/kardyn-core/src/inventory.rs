//! Deterministic, compact stacks and single-item equipment slots.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Item {
    #[serde(default = "one")]
    pub max_stack: u16,
    pub slot: Option<String>,
    #[serde(default)]
    pub modifiers: BTreeMap<String, i32>,
}

fn one() -> u16 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub capacity: u16,
    pub items: BTreeMap<String, Item>,
}

/// Save only player progress. Stack limits, slots and bonuses come from the running game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contents {
    pub counts: BTreeMap<String, u32>,
    pub equipped: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
pub struct Stack {
    pub item: String,
    pub count: u16,
}

#[derive(Debug, Serialize)]
pub struct View {
    pub capacity: u16,
    pub stacks: Vec<Stack>,
    pub equipped: BTreeMap<String, String>,
    pub modifiers: BTreeMap<String, i32>,
}

#[derive(Clone, Default)]
pub struct Inventories {
    catalogs: BTreeMap<String, Catalog>,
    contents: BTreeMap<String, Contents>,
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

impl Catalog {
    fn valid(&self) -> bool {
        (1..=256).contains(&self.capacity)
            && (1..=1024).contains(&self.items.len())
            && self.items.iter().all(|(id, item)| {
                valid_id(id)
                    && item.max_stack > 0
                    && item.slot.as_deref().is_none_or(valid_id)
                    && item.modifiers.len() <= 32
                    && item
                        .modifiers
                        .iter()
                        .all(|(key, value)| valid_id(key) && value.unsigned_abs() <= 1_000_000)
            })
    }

    fn accepts(&self, bag: &Contents) -> bool {
        if bag.counts.len() > self.capacity as usize || bag.equipped.len() > self.items.len() {
            return false;
        }
        let mut used = 0u64;
        for (id, &count) in &bag.counts {
            let Some(item) = self.items.get(id) else {
                return false;
            };
            used += u64::from(count).div_ceil(item.max_stack.into());
            if count == 0 || used > self.capacity.into() {
                return false;
            }
        }
        bag.equipped
            .iter()
            .all(|(slot, id)| self.items.get(id).and_then(|i| i.slot.as_ref()) == Some(slot))
    }
}

impl Contents {
    fn take(&mut self, id: &str, count: u32) -> bool {
        let Some(n) = self.counts.get_mut(id) else {
            return false;
        };
        if count == 0 || count > *n {
            return false;
        }
        *n -= count;
        if *n == 0 {
            self.counts.remove(id);
        }
        true
    }
}

impl Inventories {
    /// Re-entering a scene with an identical catalog preserves progress.
    pub fn configure(&mut self, owner: String, catalog: Catalog) -> bool {
        if let Some(old) = self.catalogs.get(&owner) {
            return old == &catalog;
        }
        if self.catalogs.len() >= 256 || !valid_id(&owner) || !catalog.valid() {
            return false;
        }
        self.contents.insert(owner.clone(), Contents::default());
        self.catalogs.insert(owner, catalog);
        true
    }

    pub fn contents(&self) -> &BTreeMap<String, Contents> {
        &self.contents
    }

    /// Check whether every saved owner and item fits the current catalogs without applying it.
    pub fn can_restore(&self, saved: &BTreeMap<String, Contents>) -> bool {
        saved
            .iter()
            .all(|(owner, bag)| self.catalogs.get(owner).is_some_and(|c| c.accepts(bag)))
    }

    /// Validate the entire slot before changing any owner. Older slots start new bags empty.
    pub fn restore(&mut self, saved: &BTreeMap<String, Contents>) -> bool {
        if !self.can_restore(saved) {
            return false;
        }
        for (owner, bag) in &mut self.contents {
            *bag = saved.get(owner).cloned().unwrap_or_default();
        }
        true
    }

    pub fn count(&self, owner: &str, item: &str) -> u32 {
        self.contents
            .get(owner)
            .and_then(|bag| bag.counts.get(item))
            .copied()
            .unwrap_or_default()
    }

    pub fn equipped(&self, owner: &str, slot: &str) -> Option<&str> {
        self.contents
            .get(owner)?
            .equipped
            .get(slot)
            .map(String::as_str)
    }

    pub fn modifier(&self, owner: &str, key: &str) -> i32 {
        let Some(bag) = self.contents.get(owner) else {
            return 0;
        };
        let catalog = &self.catalogs[owner];
        // At most 1024 distinct items, each contributing at most one million.
        bag.equipped
            .values()
            .filter_map(|id| catalog.items[id].modifiers.get(key))
            .sum()
    }

    pub fn inspect(&self, owner: &str) -> Option<View> {
        let bag = self.contents.get(owner)?;
        let catalog = &self.catalogs[owner];
        let mut stacks = Vec::new();
        for (id, &count) in &bag.counts {
            let limit = u32::from(catalog.items[id].max_stack);
            let mut left = count;
            while left > 0 {
                let n = left.min(limit);
                stacks.push(Stack {
                    item: id.clone(),
                    count: n as u16,
                });
                left -= n;
            }
        }
        let mut modifiers = BTreeMap::new();
        for id in bag.equipped.values() {
            for (key, value) in &catalog.items[id].modifiers {
                *modifiers.entry(key.clone()).or_default() += value;
            }
        }
        Some(View {
            capacity: catalog.capacity,
            stacks,
            equipped: bag.equipped.clone(),
            modifiers,
        })
    }

    pub fn add(&mut self, owner: &str, item: &str, count: u32) -> bool {
        let Some(catalog) = self.catalogs.get(owner) else {
            return false;
        };
        if count == 0 || !catalog.items.contains_key(item) {
            return false;
        }
        let Some(total) = self.count(owner, item).checked_add(count) else {
            return false;
        };
        let bag = self.contents.get_mut(owner).unwrap();
        let mut next = bag.clone();
        next.counts.insert(item.to_owned(), total);
        if !catalog.accepts(&next) {
            return false;
        }
        *bag = next;
        true
    }

    pub fn remove(&mut self, owner: &str, item: &str, count: u32) -> bool {
        self.contents
            .get_mut(owner)
            .is_some_and(|bag| bag.take(item, count))
    }

    pub fn transfer(&mut self, from: &str, to: &str, item: &str, count: u32) -> bool {
        if from == to || self.count(from, item) < count || !self.add(to, item, count) {
            return false;
        }
        // Source availability was checked before committing the destination.
        self.remove(from, item, count)
    }

    /// Pass None to unequip. Consume the incoming item before checking space for the old one.
    pub fn equip(&mut self, owner: &str, slot: &str, item: Option<&str>) -> bool {
        let Some(catalog) = self.catalogs.get(owner) else {
            return false;
        };
        if self.equipped(owner, slot) == item {
            return false;
        }
        let bag = self.contents.get_mut(owner).unwrap();
        let mut next = bag.clone();
        if let Some(id) = item
            && (catalog.items.get(id).and_then(|i| i.slot.as_deref()) != Some(slot)
                || !next.take(id, 1))
        {
            return false;
        }
        if let Some(old) = next.equipped.remove(slot) {
            *next.counts.entry(old).or_default() += 1;
        }
        if let Some(id) = item {
            next.equipped.insert(slot.to_owned(), id.to_owned());
        }
        if !catalog.accepts(&next) {
            return false;
        }
        *bag = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog(capacity: u16) -> Catalog {
        serde_json::from_value(json!({"capacity":capacity, "items":{
            "cell":{"maxStack":4},
            "blade":{"slot":"hand","modifiers":{"damage":3}},
            "dagger":{"slot":"hand","maxStack":2,"modifiers":{"damage":1}},
            "vest":{"slot":"armor","modifiers":{"damage":-1,"defense":4}}
        }}))
        .unwrap()
    }

    fn bags(capacity: u16) -> Inventories {
        let mut bags = Inventories::default();
        assert!(bags.configure("hero".into(), catalog(capacity)));
        bags
    }

    #[test]
    fn stack_limits_counts_and_catalogs_are_enforced() {
        let mut b = bags(2);
        assert!(b.add("hero", "cell", 3));
        assert!(b.add("hero", "cell", 4));
        assert_eq!(
            b.inspect("hero")
                .unwrap()
                .stacks
                .iter()
                .map(|s| s.count)
                .collect::<Vec<_>>(),
            [4, 3]
        );
        assert!(b.configure("hero".into(), catalog(2)));
        assert!(!b.configure("hero".into(), catalog(3)));
        for n in [0, 8, u32::MAX] {
            assert!(!b.add("hero", "cell", n));
            assert!(!b.remove("hero", "cell", n));
        }
        assert!(!b.add("hero", "missing", 1));
        assert!(!b.equip("hero", "hand", Some("cell")));
        assert!(!b.configure("bad".into(), catalog(0)));
        let mut bad = catalog(1);
        bad.items.get_mut("cell").unwrap().max_stack = 0;
        assert!(!b.configure("bad".into(), bad));
        assert_eq!(b.count("hero", "cell"), 7);
        assert!(b.remove("hero", "cell", 3));
        assert_eq!(b.inspect("hero").unwrap().stacks.len(), 1);
    }

    #[test]
    fn full_bag_accepts_only_swaps_that_free_a_stack() {
        let mut b = bags(1);
        assert!(b.add("hero", "blade", 1));
        assert!(!b.equip("hero", "armor", Some("blade")));
        assert!(b.equip("hero", "hand", Some("blade")));
        assert!(!b.remove("hero", "blade", 1));
        assert!(b.add("hero", "dagger", 2));
        assert!(!b.equip("hero", "hand", Some("dagger")));
        assert!(!b.equip("hero", "hand", None));
        assert_eq!(b.equipped("hero", "hand"), Some("blade"));
        assert_eq!(b.count("hero", "dagger"), 2);
        assert!(b.remove("hero", "dagger", 1));
        assert!(b.equip("hero", "hand", Some("dagger")));
        assert_eq!(b.count("hero", "blade"), 1);
        assert_eq!(b.modifier("hero", "damage"), 1);
    }

    #[test]
    fn modifiers_stack_only_across_worn_items() {
        let mut b = bags(2);
        for (slot, id) in [("hand", "blade"), ("armor", "vest")] {
            assert!(b.add("hero", id, 1));
            assert!(b.equip("hero", slot, Some(id)));
            assert!(!b.equip("hero", slot, Some(id)));
        }
        assert_eq!(b.modifier("hero", "damage"), 2);
        assert_eq!(b.inspect("hero").unwrap().modifiers["defense"], 4);
        assert!(b.equip("hero", "armor", None));
        assert_eq!(b.modifier("hero", "damage"), 3);
        assert_eq!(b.modifier("hero", "defense"), 0);
    }

    #[test]
    fn transfers_respect_destination_catalog_and_keep_equipped_copies() {
        let mut b = bags(2);
        let mut stash = catalog(1);
        stash.items.remove("vest");
        stash.items.get_mut("dagger").unwrap().max_stack = 1;
        assert!(b.configure("stash".into(), stash));
        assert!(b.add("hero", "dagger", 2));
        assert!(b.equip("hero", "hand", Some("dagger")));
        assert!(b.add("hero", "dagger", 1));
        assert!(b.add("hero", "vest", 1));
        let before = b.contents().clone();
        assert!(!b.transfer("hero", "stash", "vest", 1));
        assert!(!b.transfer("hero", "stash", "dagger", 2));
        assert_eq!(b.contents(), &before);
        assert!(b.transfer("hero", "stash", "dagger", 1));
        assert!(!b.transfer("hero", "stash", "dagger", 1));
        assert_eq!(b.count("hero", "dagger"), 1);
        assert_eq!(b.count("stash", "dagger"), 1);
        assert!(b.transfer("stash", "hero", "dagger", 1));
        assert_eq!(b.contents(), &before);
    }

    #[test]
    fn failed_transfers_and_invalid_restores_change_neither_owner() {
        let mut b = bags(1);
        assert!(b.configure("stash".into(), catalog(3)));
        assert!(b.add("stash", "cell", 9));
        assert!(b.transfer("stash", "hero", "cell", 3));
        let before = b.contents().clone();
        for (to, n) in [
            ("hero", 2),
            ("hero", 0),
            ("hero", 7),
            ("missing", 1),
            ("stash", 1),
        ] {
            assert!(!b.transfer("stash", to, "cell", n));
        }
        for (name, n) in [("cell", 0), ("cell", 13), ("other", 1)] {
            let mut bad = before.clone();
            bad.get_mut("hero").unwrap().counts.clear();
            bad.get_mut("stash").unwrap().counts.insert(name.into(), n);
            assert!(!b.restore(&bad));
        }
        let mut bad = before.clone();
        bad.get_mut("stash")
            .unwrap()
            .equipped
            .insert("hand".into(), "vest".into());
        assert!(!b.restore(&bad));
        assert_eq!(b.contents(), &before);
    }
}
