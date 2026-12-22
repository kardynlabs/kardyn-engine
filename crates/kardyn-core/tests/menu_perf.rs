//! Allocation regression tests and self-contained perf diagnostics for `Menu` and `InputState`.

use kardyn_core::InputState;
use kardyn_core::menu::{Action, Menu, MenuSpec};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::sync::Mutex;
use std::time::Instant;

struct CountingAlloc;

static SERIAL: Mutex<()> = Mutex::new(());

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static ALLOC_BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACKING.get() {
            ALLOC_COUNT.set(ALLOC_COUNT.get() + 1);
            ALLOC_BYTES.set(ALLOC_BYTES.get() + layout.size());
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACKING.get() {
            ALLOC_COUNT.set(ALLOC_COUNT.get() + 1);
            ALLOC_BYTES.set(ALLOC_BYTES.get() + new_size);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn measure_allocs<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    ALLOC_COUNT.set(0);
    ALLOC_BYTES.set(0);
    TRACKING.set(true);
    let result = f();
    TRACKING.set(false);
    (result, ALLOC_COUNT.get(), ALLOC_BYTES.get())
}

fn ui_axes(w: f32, h: f32) -> BTreeMap<String, f32> {
    BTreeMap::from([
        ("uiWidth".into(), w),
        ("uiHeight".into(), h),
        ("uiScale".into(), 1.5),
        ("uiInsetLeft".into(), 12.0),
        ("uiInsetTop".into(), 24.0),
        ("uiInsetRight".into(), 12.0),
        ("uiInsetBottom".into(), 16.0),
    ])
}

fn audio_settings_menu() -> Menu {
    let spec: MenuSpec = serde_json::from_value(json!({
        "width": 440,
        "height": 480,
        "pause": true,
        "root": {
            "kind": "panel",
            "theme": "dark",
            "child": {
                "kind": "flex",
                "gap": 8,
                "weights": [4, 2, 7, 7, 7, 5, 5, 5],
                "children": [
                    {"kind": "label", "text": "Soundcheck", "size": 30},
                    {"kind": "label", "text": "Adjust a level to preview", "size": 14},
                    {"kind": "slider", "id": "master", "text": "Master", "value": 80, "step": 5},
                    {"kind": "slider", "id": "music", "text": "Music", "value": 60, "step": 5},
                    {"kind": "slider", "id": "sfx", "text": "Effects", "value": 70, "step": 5},
                    {"kind": "toggle", "id": "preview", "text": "Preview", "value": true},
                    {"kind": "choice", "id": "tone", "text": "Tone", "value": "chime", "options": [
                        {"value": "chime", "text": "Chime"},
                        {"value": "bass", "text": "Bass"}
                    ]},
                    {"kind": "grid", "columns": 3, "gap": 8, "children": [
                        {"kind": "button", "id": "apply", "text": "Apply"},
                        {"kind": "button", "id": "reset", "text": "Reset"},
                        {"kind": "button", "id": "cancel", "text": "Cancel"}
                    ]}
                ]
            }
        }
    }))
    .unwrap();
    Menu::new(spec).unwrap()
}

fn listener_profile_menu() -> Menu {
    let spec: MenuSpec = serde_json::from_value(json!({
        "width": 440,
        "height": 420,
        "pause": true,
        "root": {
            "kind": "panel",
            "theme": "dark",
            "child": {
                "kind": "flex",
                "gap": 10,
                "weights": [4, 2, 23, 5],
                "children": [
                    {"kind": "label", "text": "Listener profile", "size": 28},
                    {"kind": "label", "text": "Tab to move / Apply to preview", "size": 14},
                    {"kind": "scroll", "height": 352, "child": {
                        "kind": "flex",
                        "gap": 8,
                        "children": [
                            {"kind": "input", "id": "name", "text": "Name", "value": "Renée", "maxLength": 32},
                            {"kind": "choice", "id": "language", "text": "Language", "value": "en", "options": [
                                {"value": "en", "text": "English"},
                                {"value": "es", "text": "Español"}
                            ]},
                            {"kind": "toggle", "id": "contrast", "text": "High contrast", "value": false, "onText": "Yes", "offText": "No"},
                            {"kind": "toggle", "id": "motion", "text": "Reduce motion", "value": false, "onText": "Yes", "offText": "No"},
                            {"kind": "toggle", "id": "captions", "text": "Sound captions", "value": true, "onText": "Yes", "offText": "No"},
                            {"kind": "toggle", "id": "large", "text": "Large HUD text", "value": false, "onText": "Yes", "offText": "No"}
                        ]
                    }},
                    {"kind": "grid", "columns": 2, "gap": 8, "children": [
                        {"kind": "button", "id": "apply", "text": "Apply"},
                        {"kind": "button", "id": "cancel", "text": "Cancel"}
                    ]}
                ]
            }
        }
    }))
    .unwrap();
    Menu::new(spec).unwrap()
}

fn heavy_scroll_menu() -> Menu {
    let options: Vec<Value> = (0..256)
        .map(|i| json!({"value": format!("opt_{i:03}"), "text": format!("Option {i:03}")}))
        .collect();
    let long_value = "a".repeat(1024);
    let mut nested_items = Vec::with_capacity(236);
    for i in 0..236 {
        match i % 4 {
            0 => nested_items.push(json!({"kind": "toggle", "id": format!("t{i}"), "text": format!("Toggle {i}"), "value": i % 8 == 0})),
            1 => nested_items.push(json!({"kind": "slider", "id": format!("s{i}"), "text": format!("Slider {i}"), "value": 50, "step": 5})),
            2 => nested_items.push(json!({"kind": "button", "id": format!("b{i}"), "text": format!("Button {i}")})),
            _ => nested_items.push(json!({"kind": "label", "text": format!("Label {i}"), "size": 14})),
        }
    }
    let spec: MenuSpec = serde_json::from_value(json!({
        "width": 640,
        "height": 480,
        "pause": true,
        "root": {
            "kind": "panel",
            "theme": "dark",
            "child": {
                "kind": "scroll",
                "height": 2400,
                "child": {
                    "kind": "flex",
                    "gap": 6,
                    "weights": [1, 1, 1, 16],
                    "children": [
                        {"kind": "choice", "id": "big_choice", "text": "Preset", "value": "opt_000", "options": options},
                        {"kind": "input", "id": "big_input", "text": "Notes", "value": long_value, "maxLength": 2048},
                        {"kind": "slider", "id": "top_slider", "text": "Master", "value": 50, "step": 5},
                        {"kind": "scroll", "height": 2000, "child": {
                            "kind": "grid",
                            "columns": 2,
                            "gap": 4,
                            "children": nested_items
                        }}
                    ]
                }
            }
        }
    }))
    .unwrap();
    Menu::new(spec).unwrap()
}

#[test]
fn idle_menu_update_performs_zero_heap_allocations() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut idle_empty = InputState::new();
    idle_empty.advance(BTreeSet::new(), BTreeMap::new());

    let mut idle_axes_held = InputState::new();
    idle_axes_held.advance(BTreeSet::from(["KeyW".into()]), ui_axes(1280., 720.));
    idle_axes_held.advance(BTreeSet::from(["KeyW".into()]), ui_axes(1280., 720.));

    for mut menu in [
        audio_settings_menu(),
        listener_profile_menu(),
        heavy_scroll_menu(),
    ] {
        for input in [&idle_empty, &idle_axes_held] {
            let (action, allocs, bytes) = measure_allocs(|| menu.update(input));
            assert_eq!(action, None);
            assert_eq!(allocs, 0, "idle Menu::update allocated {bytes} B");
        }
    }

    // Idle updates focused directly on large Choice (256 options) and Input (1 KiB).
    let mut heavy = heavy_scroll_menu();
    for id in ["big_choice", "big_input", "top_slider"] {
        heavy.focus = Some(id.into());
        for input in [&idle_empty, &idle_axes_held] {
            let (action, allocs, bytes) = measure_allocs(|| heavy.update(input));
            assert_eq!(action, None);
            assert_eq!(
                allocs, 0,
                "idle Menu::update on {id} allocated {allocs} ({bytes} B)"
            );
        }
    }
}

#[test]
fn menu_navigation_scroll_layout_and_controls_avoid_redundant_allocations() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut tab = InputState::new();
    tab.advance(BTreeSet::new(), BTreeMap::new());
    tab.advance(BTreeSet::from(["Tab".into()]), BTreeMap::new());

    // Warm focus buffer and scroll_offsets entries, then verify steady-state zero allocations.
    for mut menu in [
        audio_settings_menu(),
        listener_profile_menu(),
        heavy_scroll_menu(),
    ] {
        for _ in 0..16 {
            menu.update(&tab);
        }
        let (_, allocs, bytes) = measure_allocs(|| {
            for _ in 0..32 {
                assert_eq!(menu.update(&tab), None);
            }
        });
        assert_eq!(
            allocs, 0,
            "steady-state Tab navigation allocated {allocs} ({bytes} B)"
        );
    }

    // Wheel scroll on scrolling menus performs zero heap allocations once scroll entry exists.
    let mut wheel_down = InputState::new();
    wheel_down.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., -1.]);
    let mut wheel_up = InputState::new();
    wheel_up.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., 1.]);
    for mut menu in [listener_profile_menu(), heavy_scroll_menu()] {
        menu.update(&wheel_down);
        menu.update(&wheel_up);
        let (_, allocs, bytes) = measure_allocs(|| {
            for i in 0..16 {
                let inp = if i % 2 == 0 { &wheel_down } else { &wheel_up };
                assert_eq!(menu.update(inp), None);
            }
        });
        assert_eq!(
            allocs, 0,
            "steady-state wheel scroll allocated {allocs} ({bytes} B)"
        );
    }

    // Layout on a 250-node scrolling menu allocates only the cells and scrolls Vecs (no per-cell Vecs).
    let heavy = heavy_scroll_menu();
    let (layout, allocs, bytes) = measure_allocs(|| heavy.layout(1280, 720));
    assert!(layout.cells.len() > 200);
    assert_eq!(layout.scrolls.len(), 2);
    assert!(
        allocs <= 2,
        "heavy layout allocated {allocs} buffers ({bytes} B), expected <= 2"
    );

    // Cycling a 256-option Choice does not clone the options Vec.
    let mut heavy = heavy_scroll_menu();
    heavy.focus = Some("big_choice".into());
    let mut right = InputState::new();
    right.advance(BTreeSet::new(), BTreeMap::new());
    right.advance(BTreeSet::from(["ArrowRight".into()]), BTreeMap::new());
    // First select inserts key into self.values; subsequent selects only allocate the Action payload.
    assert!(matches!(heavy.update(&right), Some(Action::Select { .. })));
    let (action, allocs, bytes) = measure_allocs(|| heavy.update(&right));
    assert!(matches!(action, Some(Action::Select { .. })));
    assert!(
        allocs <= 2,
        "256-option Choice select allocated {allocs} ({bytes} B)"
    );

    // Caret moves on a 1 KiB Input allocate nothing once caret entry exists; edits only allocate Action.
    heavy.focus = Some("big_input".into());
    let mut left = InputState::new();
    left.advance(BTreeSet::new(), BTreeMap::new());
    left.advance(BTreeSet::from(["ArrowLeft".into()]), BTreeMap::new());
    heavy.update(&left);
    let (action, allocs, bytes) = measure_allocs(|| heavy.update(&left));
    assert_eq!(action, None);
    assert_eq!(
        allocs, 0,
        "caret move on 1 KiB input allocated {allocs} ({bytes} B)"
    );

    let mut commit = InputState::new();
    commit.advance(BTreeSet::new(), BTreeMap::new());
    commit.set_text_input("x");
    let mut backspace = InputState::new();
    backspace.advance(BTreeSet::new(), BTreeMap::new());
    backspace.advance(BTreeSet::from(["Backspace".into()]), BTreeMap::new());
    assert!(matches!(heavy.update(&commit), Some(Action::Edit { .. })));
    assert!(matches!(
        heavy.update(&backspace),
        Some(Action::Edit { .. })
    ));
    let (action, allocs, bytes) = measure_allocs(|| heavy.update(&commit));
    assert!(matches!(action, Some(Action::Edit { .. })));
    assert!(
        allocs <= 2,
        "steady-state text commit allocated {allocs} ({bytes} B)"
    );

    // Slider drag allocates only the returned Action::Change id in steady state.
    let mut settings = audio_settings_menu();
    let b = settings.layout(800, 600).cells[2].bounds;
    let mut click = InputState::new();
    click.advance_full(
        BTreeSet::from(["MouseLeft".into()]),
        BTreeMap::new(),
        [(b.x + b.w * 0.5) / 800., (b.y + b.h * 0.5) / 600.],
        [0.; 2],
    );
    assert!(matches!(
        settings.update(&click),
        Some(Action::Change { .. })
    ));
    let mut drag = click.clone();
    drag.advance_full(
        BTreeSet::from(["MouseLeft".into()]),
        BTreeMap::new(),
        [(b.x + b.w * 0.75) / 800., (b.y + b.h * 0.5) / 600.],
        [0.; 2],
    );
    let (action, allocs, bytes) = measure_allocs(|| settings.update(&drag));
    assert!(matches!(action, Some(Action::Change { .. })));
    assert!(
        allocs <= 1,
        "steady-state slider drag allocated {allocs} ({bytes} B)"
    );
}

#[test]
fn input_state_normal_gameplay_performs_zero_extra_allocations() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = InputState::new();
    let keys_template: BTreeSet<String> = (0..8).map(|i| format!("Key{i}")).collect();
    let frames: Vec<BTreeSet<String>> = (0..64).map(|_| keys_template.clone()).collect();

    // Warmup
    state.advance_full(keys_template.clone(), BTreeMap::new(), [0.5, 0.5], [0., 0.]);
    state.prepare_gameplay_input();

    let (_, allocs, bytes) = measure_allocs(|| {
        for keys in frames {
            state.advance_full(keys, BTreeMap::new(), [0.5, 0.5], [0., 0.]);
            state.prepare_gameplay_input();
            assert!(state.is_key_down("Key0"));
        }
    });
    assert_eq!(
        allocs, 0,
        "normal gameplay InputState::advance_full allocated {allocs} ({bytes} B)"
    );

    // After a text-edit capture cycle completes and keys are released, normal gameplay returns to 0 allocs.
    state.advance_full(keys_template.clone(), BTreeMap::new(), [0.5, 0.5], [0., 0.]);
    state.suppress_gameplay_input();
    state.prepare_gameplay_input();
    let held_captured: Vec<BTreeSet<String>> = (0..8).map(|_| keys_template.clone()).collect();
    let (_, allocs, bytes) = measure_allocs(|| {
        for keys in held_captured {
            state.advance_full(keys, BTreeMap::new(), [0.5, 0.5], [0., 0.]);
            state.prepare_gameplay_input();
            assert!(!state.is_key_down("Key0"));
        }
    });
    assert_eq!(
        allocs, 0,
        "fully captured held keys allocated {allocs} ({bytes} B)"
    );

    // Release all captured keys, then resume normal gameplay.
    state.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., 0.]);
    state.prepare_gameplay_input();
    let resumed: Vec<BTreeSet<String>> = (0..16).map(|_| keys_template.clone()).collect();
    let (_, allocs, bytes) = measure_allocs(|| {
        for keys in resumed {
            state.advance_full(keys, BTreeMap::new(), [0.5, 0.5], [0., 0.]);
            state.prepare_gameplay_input();
            assert!(state.is_key_down("Key0"));
        }
    });
    assert_eq!(
        allocs, 0,
        "post-capture normal gameplay allocated {allocs} ({bytes} B)"
    );
}

fn measure_case(name: &str, iters: usize, mut f: impl FnMut(usize)) {
    for i in 0..iters.min(200) {
        f(i);
    }
    let (_, allocs, bytes) = measure_allocs(|| {
        for i in 0..iters {
            f(i);
        }
    });
    let start = Instant::now();
    for i in 0..iters {
        f(i);
    }
    let ns = start.elapsed().as_nanos() as f64 / iters as f64;
    println!(
        "{name:<40} | {ns:9.1} ns/op | {:7.2} allocs/op | {:9.1} B/op",
        allocs as f64 / iters as f64,
        bytes as f64 / iters as f64
    );
}

#[test]
#[ignore]
fn print_menu_and_input_perf() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());

    let mut idle_empty = InputState::new();
    idle_empty.advance(BTreeSet::new(), BTreeMap::new());
    let mut idle_axes_held = InputState::new();
    idle_axes_held.advance(BTreeSet::from(["KeyW".into()]), ui_axes(1280., 720.));
    idle_axes_held.advance(BTreeSet::from(["KeyW".into()]), ui_axes(1280., 720.));
    let mut tab = InputState::new();
    tab.advance(BTreeSet::new(), BTreeMap::new());
    tab.advance(BTreeSet::from(["Tab".into()]), BTreeMap::new());
    let mut wheel_down = InputState::new();
    wheel_down.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., -1.]);
    let mut wheel_up = InputState::new();
    wheel_up.advance_full(BTreeSet::new(), BTreeMap::new(), [0.5, 0.5], [0., 1.]);

    let mut settings = audio_settings_menu();
    measure_case("audio_settings/idle", 50_000, |_| {
        black_box(settings.update(&idle_empty));
    });
    measure_case("audio_settings/idle_axes_held", 50_000, |_| {
        black_box(settings.update(&idle_axes_held));
    });
    measure_case("audio_settings/nav_tab", 20_000, |_| {
        black_box(settings.update(&tab));
    });

    let mut profile = listener_profile_menu();
    measure_case("listener_profile/idle_input", 50_000, |_| {
        black_box(profile.update(&idle_empty));
    });
    measure_case("listener_profile/idle_axes_held", 50_000, |_| {
        black_box(profile.update(&idle_axes_held));
    });
    measure_case("listener_profile/nav_tab_scroll", 20_000, |_| {
        black_box(profile.update(&tab));
    });
    measure_case("listener_profile/wheel_scroll", 20_000, |i| {
        black_box(profile.update(if i % 2 == 0 { &wheel_down } else { &wheel_up }));
    });
    measure_case("listener_profile/layout", 20_000, |_| {
        black_box(profile.layout(800, 600));
    });

    let mut heavy = heavy_scroll_menu();
    heavy.focus = Some("big_choice".into());
    measure_case("heavy_scroll/idle_choice256", 50_000, |_| {
        black_box(heavy.update(&idle_empty));
    });
    heavy.focus = Some("big_input".into());
    measure_case("heavy_scroll/idle_input1k", 50_000, |_| {
        black_box(heavy.update(&idle_empty));
    });
    heavy.focus = Some("big_choice".into());
    measure_case("heavy_scroll/idle_axes_held", 50_000, |_| {
        black_box(heavy.update(&idle_axes_held));
    });
    measure_case("heavy_scroll/nav_tab_scroll", 5_000, |_| {
        black_box(heavy.update(&tab));
    });
    measure_case("heavy_scroll/wheel_scroll", 5_000, |i| {
        black_box(heavy.update(if i % 2 == 0 { &wheel_down } else { &wheel_up }));
    });
    measure_case("heavy_scroll/layout", 5_000, |_| {
        black_box(heavy.layout(1280, 720));
    });
    heavy.focus = Some("big_input".into());
    let mut edit_in = InputState::new();
    edit_in.advance(BTreeSet::new(), BTreeMap::new());
    edit_in.set_text_input("x");
    let mut edit_bs = InputState::new();
    edit_bs.advance(BTreeSet::new(), BTreeMap::new());
    edit_bs.advance(BTreeSet::from(["Backspace".into()]), BTreeMap::new());
    measure_case("heavy_scroll/text_edit_1k", 5_000, |i| {
        black_box(heavy.update(if i % 2 == 0 { &edit_in } else { &edit_bs }));
    });

    for key_count in [0usize, 4, 8] {
        let keys_template: BTreeSet<String> = (0..key_count).map(|i| format!("Key{i}")).collect();
        let iters = 20_000usize;
        let mut state = InputState::new();
        for _ in 0..100 {
            state.advance_full(keys_template.clone(), BTreeMap::new(), [0.5, 0.5], [0., 0.]);
            state.prepare_gameplay_input();
        }
        let sets1: Vec<BTreeSet<String>> = (0..iters).map(|_| keys_template.clone()).collect();
        let (_, allocs, bytes) = measure_allocs(|| {
            for keys in sets1 {
                state.advance_full(keys, BTreeMap::new(), [0.5, 0.5], [0., 0.]);
                state.prepare_gameplay_input();
                black_box(state.is_key_down("Key0"));
            }
        });
        let sets2: Vec<BTreeSet<String>> = (0..iters).map(|_| keys_template.clone()).collect();
        let start = Instant::now();
        for keys in sets2 {
            state.advance_full(keys, BTreeMap::new(), [0.5, 0.5], [0., 0.]);
            state.prepare_gameplay_input();
            black_box(state.is_key_down("Key0"));
        }
        let ns = start.elapsed().as_nanos() as f64 / iters as f64;
        let name = format!("input/normal_gameplay_{key_count}keys");
        println!(
            "{name:<40} | {ns:9.1} ns/op | {:7.2} allocs/op | {:9.1} B/op",
            allocs as f64 / iters as f64,
            bytes as f64 / iters as f64
        );
    }
}
