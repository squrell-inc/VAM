//! A tree sink over `RcDom` that records the source line of every element.
//!
//! `RcDom` drops source positions; html5ever reports them only through
//! `TreeSink::set_current_line`, so this wrapper notes the current line on each
//! `create_element` (PP-R63).

use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::{Attribute, QualName};
use markup5ever_rcdom::{Handle, RcDom};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::issue::IssueKind;
use crate::Limits;

pub(crate) struct LineSink {
    dom: RcDom,
    line: Cell<u64>,
    lines: RefCell<HashMap<usize, u32>>,
    /// Depth of each node below the document, to stop a parse that runs far past the caps.
    depths: RefCell<HashMap<usize, usize>>,
    created: Cell<usize>,
    max_depth: usize,
    max_created: usize,
    stopped: Cell<Option<(IssueKind, u32)>>,
}

/// The parsed document and the line each element started on.
pub(crate) struct Parsed {
    pub(crate) document: Handle,
    lines: HashMap<usize, u32>,
    /// Set when parsing stopped early because the input is far past the depth or element cap
    /// (html5ever's tree building is quadratic in depth): the kind and the line it stopped at.
    pub(crate) stopped: Option<(IssueKind, u32)>,
}

impl Parsed {
    /// The line the element started on; 1 when unknown (for example a node html5ever cloned).
    pub(crate) fn line(&self, node: &Handle) -> u32 {
        self.lines
            .get(&(Rc::as_ptr(node) as usize))
            .copied()
            .unwrap_or(1)
    }
}

impl LineSink {
    fn new(limits: &Limits) -> Self {
        LineSink {
            dom: RcDom::default(),
            line: Cell::new(1),
            lines: RefCell::new(HashMap::new()),
            depths: RefCell::new(HashMap::new()),
            created: Cell::new(0),
            // html, body and a few implied elements (tbody, tr) above the page's own depth.
            max_depth: limits.depth.saturating_add(8),
            // html5ever may create a few more elements than the tree keeps (adoption agency).
            max_created: limits.elements.saturating_mul(2).saturating_add(64),
            stopped: Cell::new(None),
        }
    }

    fn current_line(&self) -> u32 {
        u32::try_from(self.line.get()).unwrap_or(u32::MAX)
    }

    fn stop(&self, kind: IssueKind) {
        if self.stopped.get().is_none() {
            self.stopped.set(Some((kind, self.current_line())));
        }
    }

    fn placed(&self, parent: &Handle, child: &NodeOrText<Handle>) {
        if let NodeOrText::AppendNode(node) = child {
            let mut depths = self.depths.borrow_mut();
            let depth = depths.get(&key(parent)).copied().unwrap_or(0) + 1;
            depths.insert(key(node), depth);
            drop(depths);
            if depth > self.max_depth {
                self.stop(IssueKind::TooDeep);
            }
        }
    }
}

fn key(node: &Handle) -> usize {
    Rc::as_ptr(node) as usize
}

impl TreeSink for LineSink {
    type Handle = Handle;
    type Output = Parsed;
    type ElemName<'a>
        = <RcDom as TreeSink>::ElemName<'a>
    where
        Self: 'a;

    fn finish(self) -> Parsed {
        Parsed {
            document: self.dom.document.clone(),
            lines: self.lines.into_inner(),
            stopped: self.stopped.get(),
        }
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {
        // Browsers recover from HTML parse errors the same way html5ever does, and the
        // re-serialised tree is what reaches the frame, so parse errors are not issues.
    }

    fn get_document(&self) -> Handle {
        self.dom.get_document()
    }

    fn elem_name<'a>(&'a self, target: &'a Handle) -> Self::ElemName<'a> {
        self.dom.elem_name(target)
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        let handle = self.dom.create_element(name, attrs, flags);
        self.lines
            .borrow_mut()
            .insert(key(&handle), self.current_line());
        self.created.set(self.created.get() + 1);
        if self.created.get() > self.max_created {
            self.stop(IssueKind::TooManyElements);
        }
        handle
    }

    fn create_comment(&self, text: StrTendril) -> Handle {
        self.dom.create_comment(text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Handle {
        self.dom.create_pi(target, data)
    }

    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        self.placed(parent, &child);
        self.dom.append(parent, child)
    }

    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        prev_element: &Handle,
        child: NodeOrText<Handle>,
    ) {
        self.placed(element, &child);
        self.dom
            .append_based_on_parent_node(element, prev_element, child)
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        self.dom
            .append_doctype_to_document(name, public_id, system_id)
    }

    fn get_template_contents(&self, target: &Handle) -> Handle {
        self.dom.get_template_contents(target)
    }

    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        self.dom.same_node(x, y)
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.dom.set_quirks_mode(mode)
    }

    fn append_before_sibling(&self, sibling: &Handle, new_node: NodeOrText<Handle>) {
        if let Some(parent) = sibling.parent.take() {
            sibling.parent.set(Some(parent.clone()));
            if let Some(parent) = parent.upgrade() {
                self.placed(&parent, &new_node);
            }
        }
        self.dom.append_before_sibling(sibling, new_node)
    }

    fn add_attrs_if_missing(&self, target: &Handle, attrs: Vec<Attribute>) {
        self.dom.add_attrs_if_missing(target, attrs)
    }

    fn remove_from_parent(&self, target: &Handle) {
        self.dom.remove_from_parent(target)
    }

    fn reparent_children(&self, node: &Handle, new_parent: &Handle) {
        self.dom.reparent_children(node, new_parent)
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &Handle) -> bool {
        self.dom.is_mathml_annotation_xml_integration_point(handle)
    }

    fn set_current_line(&self, line_number: u64) {
        self.line.set(line_number);
    }

    fn allow_declarative_shadow_roots(&self, _intended_parent: &Handle) -> bool {
        // `template` is refused, so no shadow root is ever attached.
        false
    }

    fn maybe_clone_an_option_into_selectedcontent(&self, option: &Handle) {
        self.dom.maybe_clone_an_option_into_selectedcontent(option)
    }
}

/// Parses `text` as an HTML document, in slices, stopping early once the input is far past the
/// depth or element cap.
pub(crate) fn parse(text: &str, limits: &Limits) -> Parsed {
    use html5ever::tendril::TendrilSink;
    const SLICE: usize = 8 * 1024;
    let mut parser = html5ever::parse_document(LineSink::new(limits), Default::default());
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(SLICE);
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        let (head, tail) = rest.split_at(end);
        parser.process(StrTendril::from_slice(head));
        rest = tail;
        if parser.tokenizer.sink.sink.stopped.get().is_some() {
            break;
        }
    }
    parser.finish()
}
