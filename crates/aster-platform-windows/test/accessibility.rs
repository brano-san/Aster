use super::*;
use aster_core::accessibility::{Node, Text, TextLine};
use windows::core::BSTR;
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement};

#[test]
fn native_fragment_exposes_focused_terminal_with_unicode_selection() {
    let state = State::new(HWND(1 as _));
    state.update(Tree {
        nodes: vec![
            Node {
                id: ROOT,
                parent: None,
                role: Role::Window,
                name: "Aster".into(),
                bounds: Rect::new(0.0, 0.0, 100.0, 100.0),
                focusable: false,
                selected: false,
                invokable: false,
                control: None,
                text: None,
            },
            Node {
                id: 2,
                parent: Some(ROOT),
                role: Role::Terminal,
                name: "Terminal".into(),
                bounds: Rect::new(0.0, 10.0, 100.0, 90.0),
                focusable: true,
                selected: false,
                invokable: false,
                control: None,
                text: Some(Text {
                    value: "a🙂界\nnext".into(),
                    selection: Some((1, 3)),
                    caret: Some(3),
                    lines: vec![TextLine {
                        start: 0,
                        end: 4,
                        bounds: Rect::new(0.0, 10.0, 30.0, 10.0),
                        offsets: vec![0.0, 5.0, 15.0, 25.0, 25.0],
                    }],
                }.into()),
            },
        ],
        focus: Some(2),
        announcement: None,
    });
    let simple = state.element(ROOT).unwrap();
    let root: IRawElementProviderFragmentRoot = simple.cast().unwrap();
    let child: IRawElementProviderSimple = unsafe { root.GetFocus() }.unwrap().cast().unwrap();
    let pattern: ITextProvider = unsafe { child.GetPatternProvider(UIA_TextPatternId) }
        .unwrap()
        .cast()
        .unwrap();
    unsafe {
        let ranges = pattern.GetSelection().unwrap();
        let mut raw = std::ptr::null_mut();
        SafeArrayGetElement(ranges, &0, (&mut raw as *mut *mut std::ffi::c_void).cast()).unwrap();
        let range = ITextRangeProvider::from_raw(raw);
        SafeArrayDestroy(ranges).unwrap();
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("🙂界"));
        range
            .MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, -1)
            .unwrap();
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("🙂"));
        assert_eq!(
            pattern.DocumentRange().unwrap().GetText(-1).unwrap(),
            BSTR::from("a🙂界\nnext")
        );
    }
    state.close();
    assert!(unsafe { root.GetFocus() }.is_err());
}

fn editable_pattern() -> (Arc<State>, ITextProvider) {
    editable_document("query".into())
}

fn editable_document(value: String) -> (Arc<State>, ITextProvider) {
    let state = State::new(HWND(1 as _));
    let mut tree = (*state.snapshot(ROOT).unwrap().1).clone();
    tree.nodes.push(Node {
        id: 2,
        parent: Some(ROOT),
        role: Role::Edit,
        name: "Search".into(),
        bounds: Rect::new(0.0, 0.0, 100.0, 10.0),
        focusable: true,
        selected: false,
        invokable: false,
        control: None,
        text: Some(Text {
            value,
            ..Text::default()
        }.into()),
    });
    state.update(tree);
    let edit = state.element(2).unwrap();
    let pattern: ITextProvider = unsafe { edit.GetPatternProvider(UIA_TextPatternId) }
        .unwrap()
        .cast()
        .unwrap();
    (state, pattern)
}

#[test]
fn native_text_range_reports_search_input_as_editable() {
    let (_state, pattern) = editable_pattern();
    unsafe {
        let range = pattern.DocumentRange().unwrap();
        let read_only = range.GetAttributeValue(UIA_IsReadOnlyAttributeId).unwrap();
        assert!(!bool::try_from(&read_only).unwrap());
        let editable = range
            .FindAttribute(UIA_IsReadOnlyAttributeId, &VARIANT::from(false), false)
            .unwrap();
        assert_eq!(editable.GetText(-1).unwrap(), BSTR::from("query"));
    }
}

#[test]
fn enclosing_character_trims_a_multi_character_selection() {
    let (_state, pattern) = editable_pattern();
    unsafe {
        let range = pattern.DocumentRange().unwrap();
        range.ExpandToEnclosingUnit(TextUnit_Character).unwrap();
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("q"));
    }
}

#[test]
fn character_moves_measure_index_and_boundary_storage() {
    for ch in ['a', '界'] {
        let (state, pattern) = editable_document(ch.to_string().repeat(1_200_000));
        unsafe {
            let range = pattern.DocumentRange().unwrap();
            let document = state.lock().documents[&2].clone();
            let index_bytes = std::mem::size_of_val(&*document.index().bytes);
            let move_bytes = match document.boundaries(TextUnit_Character).unwrap() {
                text::Boundaries::Characters(_) => 0,
                text::Boundaries::Offsets(points, ..) => points.bytes(),
            };
            eprintln!("character ascii={} index_bytes={index_bytes} move_bytes={move_bytes}", ch.is_ascii());
            assert_eq!(move_bytes, 0);
            assert_eq!(index_bytes, if ch.is_ascii() { 0 } else { 18_750 * size_of::<usize>() });
            for _ in 0..100 { assert_eq!(range.Move(TextUnit_Character, 1).unwrap(), 1); }
            assert_eq!(range.GetText(-1).unwrap(), BSTR::from(ch.to_string().as_str()));
            let _other = pattern.DocumentRange().unwrap();
            assert!(Arc::ptr_eq(&document, &state.lock().documents[&2]));
        }
    }
}

#[test]
fn character_ranges_keep_their_snapshot_and_clamp_across_checkpoints() {
    let (state, pattern) = editable_document(format!("{}🙂界ab", "я".repeat(63)));
    unsafe {
        let range = pattern.DocumentRange().unwrap();
        assert_eq!(range.Move(TextUnit_Character, 63).unwrap(), 63);
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("🙂"));
        assert_eq!(range.Move(TextUnit_Character, 1).unwrap(), 1);
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("界"));
        assert_eq!(range.Move(TextUnit_Character, i32::MAX).unwrap(), 2);
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("b"));
        assert_eq!(range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, 1).unwrap(), 1);
        assert_eq!(range.Move(TextUnit_Character, 3).unwrap(), 0);
        range.ExpandToEnclosingUnit(TextUnit_Character).unwrap();
        let mut tree = (*state.snapshot(ROOT).unwrap().1).clone();
        tree.nodes[1].text = Some(Text::default().into());
        state.update(tree);
        assert!(state.lock().documents.is_empty());
        let empty = pattern.DocumentRange().unwrap();
        assert_eq!(empty.Move(TextUnit_Character, -1).unwrap(), 0);
        empty.ExpandToEnclosingUnit(TextUnit_Character).unwrap();
        assert!(empty.GetText(-1).unwrap().is_empty());
        assert_eq!(range.GetText(-1).unwrap(), BSTR::from("b"));
    }
}

fn history_and_search_tree(history: &str) -> Tree {
    let node = |id, role, name: &str, value: &str| Node {
        id,
        parent: Some(ROOT),
        role,
        name: name.into(),
        bounds: Rect::new(0.0, 0.0, 100.0, 10.0),
        focusable: true,
        selected: false,
        invokable: false,
        control: None,
        text: Some(Text { value: value.into(), ..Text::default() }.into()),
    };
    Tree {
        nodes: vec![
            Node { parent: None, focusable: false, text: None, ..node(ROOT, Role::Window, "Aster", "") },
            node(2, Role::Terminal, "Terminal", history),
            node(3, Role::Edit, "Search", "query"),
        ],
        focus: Some(3),
        announcement: None,
    }
}

fn text_pattern(state: &Arc<State>, id: NodeId) -> ITextProvider {
    unsafe { state.element(id).unwrap().GetPatternProvider(UIA_TextPatternId) }
        .unwrap()
        .cast()
        .unwrap()
}

#[test]
fn search_range_releases_old_tree_but_keeps_its_text() {
    let state = State::new(HWND(1 as _));
    state.update(history_and_search_tree(&"history\n".repeat(10_000)));
    let old_tree = Arc::downgrade(&state.snapshot(ROOT).unwrap().1);
    unsafe {
        let search = text_pattern(&state, 3).DocumentRange().unwrap();
        let history = text_pattern(&state, 2).DocumentRange().unwrap();
        state.update(history_and_search_tree("fresh"));
        assert!(state.lock().documents.is_empty());
        assert!(old_tree.upgrade().is_none());
        assert_eq!(search.GetText(-1).unwrap(), BSTR::from("query"));
        assert!(!bool::try_from(&search.GetAttributeValue(UIA_IsReadOnlyAttributeId).unwrap()).unwrap());
        assert_eq!(history.Select().unwrap_err().code(), unavailable().code());
        assert_eq!(history.ScrollIntoView(true).unwrap_err().code(), unavailable().code());
    }
}

fn tab_tree(count: usize) -> Tree {
    Tree {
        nodes: (2..2 + count as u64).map(|id| Node {
            id, parent: Some(ROOT), role: Role::Tab, name: format!("Tab {id}"),
            bounds: Rect::new(0.0, 0.0, 8.0, 8.0), focusable: true, selected: false, invokable: false, control: None, text: None,
        }).collect(),
        ..Default::default()
    }
}

#[test]
fn accessibility_updates_keep_selection_events_for_stable_and_reordered_tabs() {
    for count in [16, 256] {
        let state = State::new(HWND(1 as _));
        let mut tree = tab_tree(count);
        state.update(tree.clone());
        state.lock().events.clear();
        tree.nodes[0].name.push('!');
        assert!(matches!(previous_index(&state.lock().tree, &tree), Previous::Stable));
        state.update(tree.clone());
        assert!(state.lock().events.is_empty());
        tree.nodes.rotate_right(1);
        {
            let snapshot = state.lock();
            match previous_index(&snapshot.tree, &tree) {
                Previous::Linear => assert_eq!(count, 16),
                Previous::Indexed(index) => {
                    assert_eq!(index.len(), count);
                    assert_eq!(index[&tree.nodes[0].id], &tree.nodes[0]);
                }
                Previous::Stable => panic!(),
            }
        }
        let reordered = tree.clone();
        let counts = crate::allocations(|| { state.update(reordered); });
        eprintln!("reordered nodes={count} allocation_counts={counts:?}");
        assert_eq!(counts.0, if count == 16 { 1 } else { 2 });
        assert_eq!(state.lock().events, [(ROOT, UIA_StructureChangedEventId)]);
        state.lock().events.clear();
        tree.nodes[1].selected = true;
        tree.focus = Some(tree.nodes[1].id);
        let id = tree.nodes[1].id;
        state.update(tree.clone());
        assert_eq!(state.lock().events, [(id, UIA_AutomationFocusChangedEventId), (id, UIA_SelectionItem_ElementSelectedEventId)]);
        state.lock().events.clear();
        tree.nodes.swap(0, 1);
        state.update(tree.clone());
        assert_eq!(state.lock().events, [(ROOT, UIA_StructureChangedEventId)]);
        state.lock().events.clear();
        tree.nodes.remove(0);
        tree.focus = None;
        state.update(tree);
        assert_eq!(state.lock().events, [(ROOT, UIA_StructureChangedEventId)]);
    }
}

#[test]
fn renaming_a_tab_reports_its_first_unsent_name_once() {
    let state = State::new(HWND::default());
    state.update(tab_tree(3));
    state.lock().events.clear();
    state.lock().changed.clear();
    let id = tab_tree(3).nodes[1].id;
    let original = tab_tree(3).nodes[1].name.clone();
    for (name, wake) in [("build", true), ("test", false)] {
        let mut tree = tab_tree(3);
        tree.nodes[1].name = name.into();
        assert_eq!(state.update(tree), wake);
        assert_eq!(state.lock().changed.iter().map(|node| (node.id, node.name.clone())).collect::<Vec<_>>(), [(id, original.clone())]);
        assert!(state.lock().events.is_empty());
    }
}

#[test]
fn accessibility_post_failure_retries() {
    let state = State::new(HWND(1 as _));
    let mut tree = tab_tree(2);
    let delivery = crate::hub_queue::Delivery::default();
    let mut fallback = false;
    if state.update(tree.clone()) { delivery.post(|| false, || fallback = true); }
    tree.focus = Some(2);
    assert!(!state.update(tree));
    assert!(fallback);
    let mut events = Vec::new();
    delivery.drain(|| events.append(&mut state.lock().events), || panic!());
    assert!(events.contains(&(2, UIA_AutomationFocusChangedEventId)));
    assert!(state.lock().events.is_empty());
}

#[test]
fn accessible_word_walk() {
    let (state, pattern) = editable_document("ab 界!\n".repeat(200));
    let _range = unsafe { pattern.DocumentRange().unwrap() };
    let document = state.lock().documents[&2].clone();
    let mut previous = None;
    let mut builds = 0;
    for step in 0..1000 {
        let unit = if step % 2 == 0 { TextUnit_Word } else { TextUnit_Format };
        let text::Boundaries::Offsets(points, ..) = document.boundaries(unit).unwrap() else { panic!() };
        assert_eq!([0,1,2,3].map(|n| points.at(n, |_| 0..0).unwrap()), [0,3,4,6]);
        if previous.is_none_or(|last| !std::ptr::eq(last, points)) { builds += 1; }
        previous = Some(points);
    }
    eprintln!("word_requests=1000 boundary_builds={builds}");
    assert_eq!(builds, 1);
}

#[test]
fn dense_word_snapshot_keeps_one_compact_boundary_per_segment() {
    let (state, pattern) = editable_document("a!".repeat(600_000));
    let _range = unsafe { pattern.DocumentRange().unwrap() };
    let document = state.lock().documents[&2].clone();
    let text::Boundaries::Offsets(points, ..) = document.boundaries(TextUnit_Word).unwrap() else { panic!() };
    let bytes = points.bytes();
    for pos in 0..1000 { assert_eq!(points.at(pos, |_| 0..0), Some(pos)); }
    eprintln!("MEASURE dense word bytes={bytes}");
    assert!(bytes <= 4_800_004);
}

#[test]
fn nullable_outputs_are_cleared_on_absence_and_error() {
    crate::window::with_test_window(1, |window| unsafe {
        let (state, provider) = editable_pattern();
        state.lock().hwnd = Some(window.hwnd().0 as isize);
        let root: IRawElementProviderFragmentRoot = state.element(ROOT).unwrap().cast().unwrap();
        let child = state.element(2).unwrap();
        let fragment: IRawElementProviderFragment = child.cast().unwrap();
        let range = provider.DocumentRange().unwrap();
        assert_eq!(range.CompareEndpoints(TextPatternRangeEndpoint_Start, &range, TextPatternRangeEndpoint_Start).unwrap(), 0);
        for expected in [S_OK, unavailable().code()] {
            if expected != S_OK { state.close(); }
            let check = |call: &dyn Fn(*mut *mut c_void) -> HRESULT| {
                let mut out = std::ptr::dangling_mut();
                assert_eq!(call(&mut out), expected);
                assert!(out.is_null());
            };
            check(&|out| (child.vtable().GetPatternProvider)(child.as_raw(), UIA_InvokePatternId, out));
            check(&|out| (child.vtable().HostRawElementProvider)(child.as_raw(), out));
            check(&|out| (fragment.vtable().Navigate)(fragment.as_raw(), NavigateDirection_FirstChild, out));
            check(&|out| (root.vtable().ElementProviderFromPoint)(root.as_raw(), -1e10, -1e10, out));
            check(&|out| (root.vtable().GetFocus)(root.as_raw(), out));
            check(&|out| (range.vtable().FindAttribute)(range.as_raw(), UIA_FontNameAttributeId, VARIANT::default(), BOOL(0), out));
            check(&|out| (range.vtable().FindText)(range.as_raw(), null_mut(), BOOL(0), BOOL(0), out));
        }
    });
}

#[test]
fn arrays_preserve_types_values_and_release_partial_providers() {
    use windows::Win32::System::Ole::{SafeArrayGetUBound, SafeArrayGetVartype};
    unsafe {
        let ids = Elements::Ids(&[11, -9]).array().unwrap();
        assert_eq!(SafeArrayGetVartype(ids).unwrap(), VT_I4);
        let mut id = 0i32;
        SafeArrayGetElement(ids, &1, std::ptr::from_mut(&mut id).cast()).unwrap();
        assert_eq!(id, -9);
        SafeArrayDestroy(ids).unwrap();
        let rects = Elements::Rects(&[0.75]).array().unwrap();
        assert_eq!(SafeArrayGetVartype(rects).unwrap(), VT_R8);
        let mut x = 0f64;
        SafeArrayGetElement(rects, &0, std::ptr::from_mut(&mut x).cast()).unwrap();
        assert_eq!(x, 0.75);
        SafeArrayDestroy(rects).unwrap();
        let empty = Elements::Ranges(&[]).array().unwrap();
        assert_eq!(SafeArrayGetVartype(empty).unwrap(), VT_UNKNOWN);
        assert_eq!(SafeArrayGetUBound(empty, 1).unwrap(), -1);
        SafeArrayDestroy(empty).unwrap();
    }
    let state = State::new(HWND(1 as _));
    let providers = [state.element(ROOT).unwrap(), state.element(ROOT).unwrap()];
    assert!(Elements::Providers(&providers).fill(1).is_err());
    drop(providers);
    assert_eq!(Arc::strong_count(&state), 1);
}

fn control_node(id: NodeId, role: Role, control: aster_core::accessibility::Control) -> Node {
    Node {
        id, parent: Some(ROOT), role, name: "Control".into(), bounds: Rect::new(0.0, 0.0, 8.0, 8.0),
        focusable: true, selected: false, invokable: role == Role::Button, control: Some(Box::new(control)), text: None,
    }
}

fn control_state(nodes: Vec<Node>) -> Arc<State> {
    let state = State::new(HWND(1 as _));
    let root = state.lock().tree.nodes[0].clone();
    state.update(Tree { nodes: std::iter::once(root).chain(nodes).collect(), ..Default::default() });
    state
}

#[test]
fn controls_expose_their_state_description_and_protection() {
    use aster_core::accessibility::Control;
    let state = control_state(vec![
        control_node(2, Role::CheckBox, Control { checked: Some(true), description: "Details".into(), ..Default::default() }),
        control_node(3, Role::Edit, Control { protected: true, ..Default::default() }),
        control_node(4, Role::Button, Control { disabled: true, ..Default::default() }),
    ]);
    let property = |id, property| unsafe { state.element(id).unwrap().GetPropertyValue(property) }.unwrap();
    let flag = |id, name| bool::try_from(&property(id, name)).unwrap();
    assert_eq!(i32::try_from(&property(2, UIA_ControlTypePropertyId)).unwrap(), UIA_CheckBoxControlTypeId.0);
    assert_eq!(BSTR::try_from(&property(2, UIA_FullDescriptionPropertyId)).unwrap(), BSTR::from("Details"));
    assert!(!flag(2, UIA_IsPasswordPropertyId) && flag(3, UIA_IsPasswordPropertyId));
    assert!(flag(2, UIA_IsEnabledPropertyId) && !flag(4, UIA_IsEnabledPropertyId));
    let toggle: IToggleProvider = unsafe { state.element(2).unwrap().GetPatternProvider(UIA_TogglePatternId) }.unwrap().cast().unwrap();
    assert_eq!(unsafe { toggle.ToggleState() }.unwrap(), ToggleState_On);
    assert!(unsafe { state.element(4).unwrap().GetPatternProvider(UIA_TogglePatternId) }.is_err());
    assert_eq!(state.action(Action::Toggle(4)).unwrap_err().code(), invalid_operation().code());
}

#[test]
fn a_changed_control_reports_only_the_properties_that_differ() {
    use aster_core::accessibility::Control;
    let old = control_node(2, Role::CheckBox, Control { checked: Some(false), description: "Before".into(), ..Default::default() });
    let new = control_node(2, Role::CheckBox, Control { checked: Some(true), description: "After".into(), disabled: true, ..Default::default() });
    let ids = |old: &Node, new: &Node| property_changes(old, new).into_iter().map(|change| change.0).collect::<Vec<_>>();
    assert_eq!(ids(&old, &old), []);
    assert_eq!(ids(&old, &new), [UIA_FullDescriptionPropertyId, UIA_IsEnabledPropertyId, UIA_ToggleToggleStatePropertyId]);
    let state = control_state(vec![old]);
    state.lock().changed.clear();
    state.lock().events.clear();
    let mut tree = (*state.lock().tree).clone();
    tree.nodes[1] = new;
    assert!(state.update(tree));
    assert_eq!(state.lock().changed.len(), 1);
}

#[test]
fn a_combo_box_exposes_its_value_and_its_open_list() {
    use aster_core::accessibility::{Control, Text};
    let combo = |text: &str, expanded, settable| Node {
        text: Some(Text { value: text.into(), ..Default::default() }.into()),
        ..control_node(2, Role::ComboBox, Control { expanded: Some(expanded), settable, ..Default::default() })
    };
    let state = control_state(vec![combo("Bar", false, true)]);
    let element = state.element(2).unwrap();
    let value: IValueProvider = unsafe { element.GetPatternProvider(UIA_ValuePatternId) }.unwrap().cast().unwrap();
    assert_eq!(unsafe { value.Value() }.unwrap(), BSTR::from("Bar"));
    assert!(!unsafe { value.IsReadOnly() }.unwrap().as_bool());
    assert!(unsafe { value.SetValue(windows::core::PCWSTR::null()) }.is_err());
    let list: IExpandCollapseProvider = unsafe { element.GetPatternProvider(UIA_ExpandCollapsePatternId) }.unwrap().cast().unwrap();
    assert_eq!(unsafe { list.ExpandCollapseState() }.unwrap(), ExpandCollapseState_Collapsed);
    state.lock().changed.clear();
    let mut tree = (*state.lock().tree).clone();
    tree.nodes[1] = combo("Block", true, false);
    state.update(tree);
    let old = state.lock().changed[0].clone();
    let changes = property_changes(&old, &state.lock().tree.nodes[1]);
    assert_eq!(changes.iter().map(|change| change.0).collect::<Vec<_>>(), [UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_ValueValuePropertyId]);
    assert!(unsafe { value.IsReadOnly() }.unwrap().as_bool());
    assert_eq!(state.action(Action::SetValue(2, "Beam".into())).unwrap_err().code(), invalid_operation().code());
}
