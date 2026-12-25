#![allow(non_upper_case_globals)]

mod text;

use aster_core::accessibility::{Action, Node, NodeId, Role, Tree, ROOT};
use aster_gfx::render::Rect;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::core::{implement, Error, IUnknown, Interface, Result, BOOL, BSTR, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    E_INVALIDARG, E_OUTOFMEMORY, HWND, LPARAM, LRESULT, POINT, S_OK, WPARAM,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4, VT_R8, VT_UNKNOWN};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, PostMessageW, WM_APP};

pub(super) const MESSAGE: u32 = WM_APP + 4;

pub(super) struct Accessibility {
    state: Arc<State>,
    provider: IRawElementProviderSimple,
}

impl Accessibility {
    pub(super) fn new(hwnd: HWND) -> Self {
        let state = State::new(hwnd);
        let provider = state.element(ROOT).expect("fragment root interface");
        Self { state, provider }
    }

    pub(super) fn update(&self, tree: Tree) -> bool {
        self.state.update(tree)
    }

    pub(super) fn raw(&self, hwnd: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &self.provider) }
    }

    pub(super) fn disconnect(&self, hwnd: HWND) {
        self.state.close();
        unsafe {
            let _ = UiaReturnRawElementProvider(
                hwnd,
                WPARAM(0),
                LPARAM(0),
                None::<&IRawElementProviderSimple>,
            );
            let _ = UiaDisconnectProvider(&self.provider);
        }
    }

    pub(super) fn drain_actions(&self) -> VecDeque<Action> {
        let mut snapshot = self.state.lock();
        std::mem::take(&mut snapshot.actions)
            .into_iter()
            .filter(|pending| pending.is_current(&snapshot.tree))
            .map(|pending| pending.action)
            .collect()
    }

    pub(super) fn notify(&self) {
        let (pending, changed) = {
            let mut snapshot = self.state.lock();
            (std::mem::take(&mut snapshot.events), std::mem::take(&mut snapshot.changed))
        };
        if (pending.is_empty() && changed.is_empty()) || !unsafe { UiaClientsAreListening().as_bool() } {
            return;
        }
        for old in changed {
            let changes = self.state.lock().tree.node(old.id).map(|node| property_changes(&old, node)).unwrap_or_default();
            if changes.is_empty() { continue; }
            let Ok(element) = self.state.element(old.id) else { continue };
            for (property, before, after) in changes {
                let _ = unsafe { UiaRaiseAutomationPropertyChangedEvent(&element, property, &before, &after) };
            }
        }
        for (id, event) in pending {
            if event == UIA_AutomationFocusChangedEventId
                && self.state.lock().tree.focus != Some(id)
            {
                continue;
            }
            if event == UIA_SelectionItem_ElementSelectedEventId
                && !self
                    .state
                    .lock()
                    .tree
                    .node(id)
                    .is_some_and(|node| node.selected)
            {
                continue;
            }
            if let Ok(element) = self.state.element(id) {
                unsafe {
                    if event == UIA_NotificationEventId {
                        let tree = self.state.lock().tree.clone();
                        if tree.focus != Some(id) { continue; }
                        let announcement = tree.fresh_announcement(&mut self.state.lock().last_announcement);
                        if let Some((_, text)) = announcement {
                            let _ = UiaRaiseNotificationEvent(&element, NotificationKind_Other, NotificationProcessing_CurrentThenMostRecent,
                                &BSTR::from(text), &BSTR::from("aster.terminal.output"));
                        }
                    } else if event == UIA_StructureChangedEventId {
                        let _ = UiaRaiseStructureChangedEvent(
                            &element,
                            StructureChangeType_ChildrenInvalidated,
                            null_mut(),
                            0,
                        );
                    } else {
                        let _ = UiaRaiseAutomationEvent(&element, event);
                    }
                }
            }
        }
    }
}

fn toggle_state(checked: bool) -> ToggleState { if checked { ToggleState_On } else { ToggleState_Off } }

fn expand_state(expanded: bool) -> ExpandCollapseState { if expanded { ExpandCollapseState_Expanded } else { ExpandCollapseState_Collapsed } }

fn value(node: &Node) -> Option<&str> {
    node.text.as_ref().filter(|_| node.role == Role::ComboBox || node.control().settable).map(|text| text.value.as_str())
}

fn property_changes(old: &Node, new: &Node) -> Vec<(UIA_PROPERTY_ID, VARIANT, VARIANT)> {
    let (before, after) = (old.control(), new.control());
    let mut changes = Vec::new();
    if old.name != new.name { changes.push((UIA_NamePropertyId, old.name.as_str().into(), new.name.as_str().into())); }
    if before.description != after.description {
        changes.push((UIA_FullDescriptionPropertyId, before.description.as_str().into(), after.description.as_str().into()));
    }
    if before.disabled != after.disabled { changes.push((UIA_IsEnabledPropertyId, (!before.disabled).into(), (!after.disabled).into())); }
    if let (Some(before), Some(after)) = (before.checked, after.checked) {
        if before != after { changes.push((UIA_ToggleToggleStatePropertyId, toggle_state(before).0.into(), toggle_state(after).0.into())); }
    }
    if let (Some(before), Some(after)) = (before.expanded, after.expanded) {
        if before != after { changes.push((UIA_ExpandCollapseExpandCollapseStatePropertyId, expand_state(before).0.into(), expand_state(after).0.into())); }
    }
    if let (Some(before), Some(after)) = (value(old), value(new)) {
        if before != after { changes.push((UIA_ValueValuePropertyId, before.into(), after.into())); }
    }
    changes
}

enum Previous<'a> {
    Stable,
    Linear,
    Indexed(std::collections::HashMap<NodeId, &'a Node>),
}

fn previous_index<'a>(old: &'a Tree, tree: &Tree) -> Previous<'a> {
    let topology = |node: &Node| (node.id, node.parent, node.role);
    if old.nodes.iter().map(topology).eq(tree.nodes.iter().map(topology)) { return Previous::Stable; }
    if old.nodes.len().min(tree.nodes.len()) <= 16 { return Previous::Linear; }
    Previous::Indexed(old.nodes.iter().rev().map(|node| (node.id, node)).collect())
}

struct State(Mutex<Snapshot>);

struct Snapshot {
    hwnd: Option<isize>,
    tree: Arc<Tree>,
    documents: std::collections::HashMap<NodeId, Arc<text::Document>>,
    events: Vec<(NodeId, UIA_EVENT_ID)>,
    changed: Vec<Node>,
    last_announcement: Option<u64>,
    actions: VecDeque<PendingAction>,
}

struct PendingAction {
    action: Action,
    document: Option<aster_core::accessibility::Document>,
}

impl PendingAction {
    fn is_current(&self, tree: &Tree) -> bool {
        if let (Action::SelectText { node, .. } | Action::RevealText { node, .. }, Some(document)) = (&self.action, &self.document) {
            return node_text(tree, *node) == Some(document.value.as_str());
        }
        true
    }
}

fn node_text(tree: &Tree, node: NodeId) -> Option<&str> {
    tree.node(node)?
        .text
        .as_ref()
        .map(|text| text.value.as_str())
}

impl State {
    fn new(hwnd: HWND) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Snapshot {
            hwnd: Some(hwnd.0 as isize),
            tree: Arc::new(Tree {
                nodes: vec![Node {
                    id: ROOT,
                    parent: None,
                    role: Role::Window,
                    name: "Aster".into(),
                    bounds: Rect::default(),
                    focusable: false,
                    selected: false,
                    invokable: false,
                    text: None,
                    control: None,
                }],
                focus: None,
                announcement: None,
            }),
            documents: Default::default(),
            events: Vec::new(),
            changed: Vec::new(),
            last_announcement: None,
            actions: VecDeque::new(),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Snapshot> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn update(&self, tree: Tree) -> bool {
        let mut snapshot = self.lock();
        if snapshot.hwnd.is_none() { return false; }
        let old = Arc::clone(&snapshot.tree);
        if old.as_ref() == &tree {
            return false;
        }
        let Snapshot { events, changed, .. } = &mut *snapshot;
        let wake = events.is_empty() && changed.is_empty();
        let mut push = |id, event| {
            if !events.contains(&(id, event)) {
                events.push((id, event));
            }
        };
        let index = previous_index(&old, &tree);
        if !matches!(index, Previous::Stable) {
            push(ROOT, UIA_StructureChangedEventId);
        }
        if old.focus != tree.focus {
            if let Some(focus) = tree.focus {
                push(focus, UIA_AutomationFocusChangedEventId);
            }
        }
        if let Some((_, id, _)) = tree.announcement.as_ref().filter(|a| Some(*a) != old.announcement.as_ref()) {
            push(*id, UIA_NotificationEventId);
        }
        for (position, node) in tree.nodes.iter().enumerate() {
            let previous = match &index {
                Previous::Stable => old.nodes.get(position),
                Previous::Linear => old.nodes.iter().find(|old| old.id == node.id),
                Previous::Indexed(index) => index.get(&node.id).copied(),
            };
            if let Some(old) = previous.filter(|old| (&old.name, &old.control, value(old)) != (&node.name, &node.control, value(node)) && !changed.iter().any(|old| old.id == node.id)) {
                changed.push(Node { text: old.text.clone().filter(|_| value(old).is_some()), ..old.clone() });
            }
            if node.selected
                && is_selection_item(node.role)
                && !previous.is_some_and(|old| old.selected)
            {
                push(node.id, UIA_SelectionItem_ElementSelectedEventId);
            }
            if let (Some(text), Some(previous)) =
                (&node.text, previous.and_then(|old| old.text.as_ref()))
            {
                if text.value != previous.value {
                    push(node.id, UIA_Text_TextChangedEventId);
                }
                if (text.selection, text.caret) != (previous.selection, previous.caret) {
                    push(node.id, UIA_Text_TextSelectionChangedEventId);
                }
            }
        }
        let post = wake && !(events.is_empty() && changed.is_empty());
        snapshot.documents.clear();
        snapshot.tree = Arc::new(tree);
        post
    }

    fn close(&self) {
        let mut snapshot = self.lock();
        snapshot.hwnd = None;
        snapshot.documents.clear();
        snapshot.tree = Arc::new(Tree::default());
        snapshot.actions.clear();
        snapshot.events.clear();
        snapshot.changed.clear();
    }

    fn snapshot(&self, id: NodeId) -> Result<(HWND, Arc<Tree>)> {
        let snapshot = self.lock();
        let hwnd = snapshot
            .hwnd
            .filter(|_| snapshot.tree.node(id).is_some())
            .ok_or_else(unavailable)?;
        Ok((HWND(hwnd as _), Arc::clone(&snapshot.tree)))
    }

    fn element(self: &Arc<Self>, id: NodeId) -> Result<IRawElementProviderSimple> {
        self.snapshot(id)?;
        let handle = ElementHandle {
            state: Arc::clone(self),
            id,
        };
        Ok(if id == ROOT {
            RootElement(handle).into()
        } else {
            Element(handle).into()
        })
    }

    fn action(&self, action: Action) -> Result<()> {
        self.queue_action(PendingAction {
            action,
            document: None,
        })
    }

    fn queue_action(&self, pending: PendingAction) -> Result<()> {
        let mut snapshot = self.lock();
        let hwnd = snapshot.hwnd.ok_or_else(unavailable)?;
        let id = match pending.action {
            Action::Focus(id) | Action::Invoke(id) | Action::SelectItem(id) | Action::Toggle(id) | Action::Expand(id, _) | Action::SetValue(id, _) => id,
            Action::SelectText { node, .. } | Action::RevealText { node, .. } => node,
        };
        let node = snapshot.tree.node(id).ok_or_else(unavailable)?;
        let supported = match pending.action {
            Action::Focus(_) => node.focusable || id == ROOT,
            Action::Invoke(_) => node.invokable,
            Action::Toggle(_) => node.control().checked.is_some() && !node.control().disabled,
            Action::Expand(..) => node.control().expanded.is_some() && !node.control().disabled,
            Action::SetValue(..) => node.control().settable && !node.control().disabled,
            Action::SelectItem(_) => is_selection_item(node.role),
            Action::SelectText { .. } | Action::RevealText { .. } => node.role == Role::Terminal && node.text.is_some(),
        };
        if !supported {
            return Err(invalid_operation());
        }
        if !pending.is_current(&snapshot.tree) {
            return Err(unavailable());
        }
        post_message(hwnd)?;
        snapshot.actions.push_back(pending);
        Ok(())
    }
}

fn post_message(hwnd: isize) -> Result<()> {
    unsafe { PostMessageW(Some(HWND(hwnd as _)), MESSAGE, WPARAM(0), LPARAM(0)) }
}

fn unavailable() -> Error {
    HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32).into()
}
fn invalid_operation() -> Error {
    HRESULT(UIA_E_INVALIDOPERATION as i32).into()
}
fn absent() -> Error {
    Error::from_hresult(S_OK)
}

fn origin(hwnd: HWND) -> Result<POINT> {
    let mut point = POINT::default();
    unsafe { ClientToScreen(hwnd, &mut point) }.ok()?;
    Ok(point)
}

fn screen_rect(bounds: Rect, origin: POINT) -> UiaRect {
    UiaRect {
        left: f64::from(bounds.x) + f64::from(origin.x),
        top: f64::from(bounds.y) + f64::from(origin.y),
        width: f64::from(bounds.w),
        height: f64::from(bounds.h),
    }
}

#[derive(Clone, Copy)]
enum Elements<'a> {
    Ids(&'a [i32]),
    Rects(&'a [f64]),
    Providers(&'a [IRawElementProviderSimple]),
    Ranges(&'a [ITextRangeProvider]),
}

impl Elements<'_> {
    fn len(self) -> usize {
        match self {
            Self::Ids(values) => values.len(),
            Self::Rects(values) => values.len(),
            Self::Providers(values) => values.len(),
            Self::Ranges(values) => values.len(),
        }
    }

    fn array(self) -> Result<*mut SAFEARRAY> {
        let count = i32::try_from(self.len()).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
        self.fill(count as u32)
    }

    fn fill(self, count: u32) -> Result<*mut SAFEARRAY> {
        let kind = match self {
            Self::Ids(_) => VT_I4,
            Self::Rects(_) => VT_R8,
            Self::Providers(_) | Self::Ranges(_) => VT_UNKNOWN,
        };
        let array = unsafe { SafeArrayCreateVector(kind, 0, count) };
        if array.is_null() { return Err(E_OUTOFMEMORY.into()); }
        for index in 0..self.len() {
            let value: *const c_void = match self {
                Self::Ids(values) => std::ptr::from_ref(&values[index]).cast(),
                Self::Rects(values) => std::ptr::from_ref(&values[index]).cast(),
                Self::Providers(values) => values[index].as_raw(),
                Self::Ranges(values) => values[index].as_raw(),
            };
            if let Err(error) = unsafe { SafeArrayPutElement(array, &(index as i32), value) } {
                unsafe { let _ = SafeArrayDestroy(array); }
                return Err(error);
            }
        }
        Ok(array)
    }
}

fn control_type(role: Role) -> UIA_CONTROLTYPE_ID {
    match role {
        Role::Window => UIA_WindowControlTypeId,
        Role::TabList => UIA_TabControlTypeId,
        Role::Tab => UIA_TabItemControlTypeId,
        Role::Terminal => UIA_DocumentControlTypeId,
        Role::Dialog => UIA_PaneControlTypeId,
        Role::Edit => UIA_EditControlTypeId,
        Role::List => UIA_ListControlTypeId,
        Role::ListItem => UIA_ListItemControlTypeId,
        Role::Button => UIA_ButtonControlTypeId,
        Role::CheckBox => UIA_CheckBoxControlTypeId,
        Role::MenuItem => UIA_MenuItemControlTypeId,
        Role::ComboBox => UIA_ComboBoxControlTypeId,
        Role::Group => UIA_GroupControlTypeId,
        Role::Label => UIA_TextControlTypeId,
    }
}

fn is_selection_item(role: Role) -> bool {
    matches!(role, Role::Tab | Role::ListItem)
}

fn is_selection_container(role: Role) -> bool {
    matches!(role, Role::TabList | Role::List)
}

#[derive(Clone)]
struct ElementHandle {
    state: Arc<State>,
    id: NodeId,
}

impl ElementHandle {
    fn snapshot(&self) -> Result<(HWND, Arc<Tree>)> {
        self.state.snapshot(self.id)
    }

    fn element(&self) -> Result<IRawElementProviderSimple> {
        self.state.element(self.id)
    }

    fn property(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let (hwnd, tree) = self.snapshot()?;
        let node = tree.node(self.id).ok_or_else(unavailable)?;
        Ok(match property {
            UIA_NamePropertyId => node.name.as_str().into(),
            UIA_ControlTypePropertyId => control_type(node.role).0.into(),
            UIA_AutomationIdPropertyId => format!("aster-{}", self.id).as_str().into(),
            UIA_FullDescriptionPropertyId => node.control().description.as_str().into(),
            UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => true.into(),
            UIA_IsEnabledPropertyId => (!node.control().disabled).into(),
            UIA_IsPasswordPropertyId => node.control().protected.into(),
            UIA_IsKeyboardFocusablePropertyId => node.focusable.into(),
            UIA_HasKeyboardFocusPropertyId => (tree.focus == Some(self.id)).into(),
            UIA_IsOffscreenPropertyId => unsafe {
                (!IsWindowVisible(hwnd).as_bool()
                    || IsIconic(hwnd).as_bool()
                    || node.bounds.w <= 0.0
                    || node.bounds.h <= 0.0)
                    .into()
            },
            UIA_IsDialogPropertyId => (node.role == Role::Dialog).into(),
            UIA_IsInvokePatternAvailablePropertyId => node.invokable.into(),
            UIA_IsSelectionPatternAvailablePropertyId => is_selection_container(node.role).into(),
            UIA_IsSelectionItemPatternAvailablePropertyId => is_selection_item(node.role).into(),
            UIA_SelectionItemIsSelectedPropertyId => node.selected.into(),
            UIA_IsTogglePatternAvailablePropertyId => node.control().checked.is_some().into(),
            UIA_ToggleToggleStatePropertyId => node.control().checked.map_or_else(VARIANT::default, |checked| toggle_state(checked).0.into()),
            UIA_IsExpandCollapsePatternAvailablePropertyId => node.control().expanded.is_some().into(),
            UIA_ExpandCollapseExpandCollapseStatePropertyId => node.control().expanded.map_or_else(VARIANT::default, |expanded| expand_state(expanded).0.into()),
            UIA_IsValuePatternAvailablePropertyId => value(node).is_some().into(),
            UIA_ValueValuePropertyId => value(node).map_or_else(VARIANT::default, Into::into),
            UIA_ValueIsReadOnlyPropertyId => (!node.control().settable).into(),
            UIA_IsTextPatternAvailablePropertyId | UIA_IsTextPattern2AvailablePropertyId => {
                node.text.is_some().into()
            }
            _ => VARIANT::default(),
        })
    }

    fn pattern(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let (_, tree) = self.snapshot()?;
        let node = tree.node(self.id).ok_or_else(unavailable)?;
        match pattern {
            UIA_InvokePatternId if node.invokable => {
                Ok(IInvokeProvider::from(Invoke(self.clone())).into())
            }
            UIA_SelectionPatternId if is_selection_container(node.role) => {
                Ok(ISelectionProvider::from(Selection(self.clone())).into())
            }
            UIA_SelectionItemPatternId if is_selection_item(node.role) => {
                Ok(ISelectionItemProvider::from(SelectionItem(self.clone())).into())
            }
            UIA_TogglePatternId if node.control().checked.is_some() => {
                Ok(IToggleProvider::from(Toggle(self.clone())).into())
            }
            UIA_ExpandCollapsePatternId if node.control().expanded.is_some() => {
                Ok(IExpandCollapseProvider::from(ExpandCollapse(self.clone())).into())
            }
            UIA_ValuePatternId if value(node).is_some() => {
                Ok(IValueProvider::from(Value(self.clone())).into())
            }
            UIA_TextPatternId | UIA_TextPattern2Id if node.text.is_some() => {
                Ok(ITextProvider2::from(text::Provider(self.clone())).into())
            }
            _ => Err(absent()),
        }
    }

    fn navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let (_, tree) = self.snapshot()?;
        let node = tree.node(self.id).ok_or_else(unavailable)?;
        let target = match direction {
            NavigateDirection_Parent => node.parent,
            NavigateDirection_FirstChild => tree
                .nodes
                .iter()
                .find(|n| n.parent == Some(self.id))
                .map(|n| n.id),
            NavigateDirection_LastChild => tree
                .nodes
                .iter()
                .rev()
                .find(|n| n.parent == Some(self.id))
                .map(|n| n.id),
            NavigateDirection_NextSibling => {
                if node.parent.is_none() {
                    return Err(absent());
                }
                tree.nodes
                    .iter()
                    .skip_while(|n| n.id != self.id)
                    .skip(1)
                    .find(|n| n.parent == node.parent)
                    .map(|n| n.id)
            }
            NavigateDirection_PreviousSibling => {
                if node.parent.is_none() {
                    return Err(absent());
                }
                tree.nodes
                    .iter()
                    .rev()
                    .skip_while(|n| n.id != self.id)
                    .skip(1)
                    .find(|n| n.parent == node.parent)
                    .map(|n| n.id)
            }
            _ => return Err(E_INVALIDARG.into()),
        };
        self.state.element(target.ok_or_else(absent)?)?.cast()
    }

    fn runtime_id(&self) -> Result<*mut SAFEARRAY> {
        self.snapshot()?;
        if self.id == ROOT {
            return Ok(null_mut());
        }
        Elements::Ids(&[UiaAppendRuntimeId as i32, self.id as i32, (self.id >> 32) as i32]).array()
    }

    fn bounds(&self) -> Result<UiaRect> {
        let (hwnd, tree) = self.snapshot()?;
        let bounds = tree.node(self.id).ok_or_else(unavailable)?.bounds;
        if !unsafe { IsWindowVisible(hwnd).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
            return Ok(UiaRect::default());
        }
        Ok(screen_rect(bounds, origin(hwnd)?))
    }
}

#[implement(IRawElementProviderSimple, IRawElementProviderFragment)]
struct Element(ElementHandle);

#[implement(IRawElementProviderSimple, IRawElementProviderFragment, IRawElementProviderFragmentRoot)]
struct RootElement(ElementHandle);

macro_rules! implement_element {
    ($($element:ty),+ $(,)?) => {$(
        impl IRawElementProviderSimple_Impl for $element {
            fn ProviderOptions(&self) -> Result<ProviderOptions> {
                Ok(ProviderOptions_ServerSideProvider)
            }
            fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
                self.0.pattern(pattern)
            }
            fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
                self.0.property(property)
            }
            fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
                let (hwnd, _) = self.0.snapshot()?;
                if self.0.id == ROOT { unsafe { UiaHostProviderFromHwnd(hwnd) } } else { Err(absent()) }
            }
        }
        impl IRawElementProviderFragment_Impl for $element {
            fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
                self.0.navigate(direction)
            }
            fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
                self.0.runtime_id()
            }
            fn BoundingRectangle(&self) -> Result<UiaRect> {
                self.0.bounds()
            }
            fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
                self.0.snapshot()?;
                Ok(null_mut())
            }
            fn SetFocus(&self) -> Result<()> {
                self.0.state.action(Action::Focus(self.0.id))
            }
            fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
                self.0.state.element(ROOT)?.cast()
            }
        }
    )+};
}

implement_element!(Element_Impl, RootElement_Impl);

impl IRawElementProviderFragmentRoot_Impl for RootElement_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let (hwnd, tree) = self.0.snapshot()?;
        let point = origin(hwnd)?;
        let x = (x - f64::from(point.x)) as f32;
        let y = (y - f64::from(point.y)) as f32;
        let node = tree
            .nodes
            .iter()
            .rev()
            .find(|node| node.bounds.contains(x, y))
            .ok_or_else(absent)?;
        self.0.state.element(node.id)?.cast()
    }

    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let (_, tree) = self.0.snapshot()?;
        self.0.state.element(tree.focus.ok_or_else(absent)?)?.cast()
    }
}

#[implement(IInvokeProvider)]
struct Invoke(ElementHandle);

impl IInvokeProvider_Impl for Invoke_Impl {
    fn Invoke(&self) -> Result<()> {
        self.0.state.action(Action::Invoke(self.0.id))
    }
}

#[implement(IToggleProvider)]
struct Toggle(ElementHandle);

impl IToggleProvider_Impl for Toggle_Impl {
    fn Toggle(&self) -> Result<()> {
        self.0.state.action(Action::Toggle(self.0.id))
    }

    fn ToggleState(&self) -> Result<ToggleState> {
        let (_, tree) = self.0.snapshot()?;
        tree.node(self.0.id).and_then(|node| node.control().checked).map(toggle_state).ok_or_else(unavailable)
    }
}

#[implement(IExpandCollapseProvider)]
struct ExpandCollapse(ElementHandle);

impl IExpandCollapseProvider_Impl for ExpandCollapse_Impl {
    fn Expand(&self) -> Result<()> {
        self.0.state.action(Action::Expand(self.0.id, true))
    }

    fn Collapse(&self) -> Result<()> {
        self.0.state.action(Action::Expand(self.0.id, false))
    }

    fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
        let (_, tree) = self.0.snapshot()?;
        tree.node(self.0.id).and_then(|node| node.control().expanded).map(expand_state).ok_or_else(unavailable)
    }
}

#[implement(IValueProvider)]
struct Value(ElementHandle);

impl IValueProvider_Impl for Value_Impl {
    fn SetValue(&self, text: &PCWSTR) -> Result<()> {
        if text.is_null() { return Err(E_INVALIDARG.into()); }
        let text = String::from_utf16_lossy(unsafe { text.as_wide() });
        self.0.state.action(Action::SetValue(self.0.id, text))
    }

    fn Value(&self) -> Result<BSTR> {
        let (_, tree) = self.0.snapshot()?;
        tree.node(self.0.id).and_then(value).map(BSTR::from).ok_or_else(unavailable)
    }

    fn IsReadOnly(&self) -> Result<BOOL> {
        let (_, tree) = self.0.snapshot()?;
        Ok((!tree.node(self.0.id).ok_or_else(unavailable)?.control().settable).into())
    }
}

#[implement(ISelectionProvider)]
struct Selection(ElementHandle);

impl ISelectionProvider_Impl for Selection_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        let (_, tree) = self.0.snapshot()?;
        let selected = tree
            .nodes
            .iter()
            .filter(|node| node.parent == Some(self.0.id) && node.selected)
            .map(|node| self.0.state.element(node.id))
            .collect::<Result<Vec<_>>>()?;
        Elements::Providers(&selected).array()
    }

    fn CanSelectMultiple(&self) -> Result<BOOL> {
        Ok(false.into())
    }

    fn IsSelectionRequired(&self) -> Result<BOOL> {
        let (_, tree) = self.0.snapshot()?;
        Ok((tree
            .node(self.0.id)
            .is_some_and(|node| node.role == Role::TabList)
            && tree.nodes.iter().any(|node| node.parent == Some(self.0.id)))
        .into())
    }
}

#[implement(ISelectionItemProvider)]
struct SelectionItem(ElementHandle);

impl ISelectionItemProvider_Impl for SelectionItem_Impl {
    fn Select(&self) -> Result<()> {
        self.0.state.action(Action::SelectItem(self.0.id))
    }

    fn AddToSelection(&self) -> Result<()> {
        let (_, tree) = self.0.snapshot()?;
        let node = tree.node(self.0.id).ok_or_else(unavailable)?;
        if node.selected {
            Ok(())
        } else if tree
            .nodes
            .iter()
            .any(|item| item.parent == node.parent && item.selected)
        {
            Err(invalid_operation())
        } else {
            self.Select()
        }
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        if self.IsSelected()?.as_bool() {
            Err(invalid_operation())
        } else {
            Ok(())
        }
    }

    fn IsSelected(&self) -> Result<BOOL> {
        let (_, tree) = self.0.snapshot()?;
        Ok(tree
            .node(self.0.id)
            .ok_or_else(unavailable)?
            .selected
            .into())
    }

    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        let (_, tree) = self.0.snapshot()?;
        let parent = tree
            .node(self.0.id)
            .and_then(|node| node.parent)
            .ok_or_else(unavailable)?;
        self.0.state.element(parent)
    }
}

#[cfg(test)]
#[path = "../test/accessibility.rs"]
mod tests;
