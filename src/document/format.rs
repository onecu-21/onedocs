//! 글자 서식과 문단 정렬 바꾸기.

use std::rc::Rc;

use super::{
    Document, Edit, coalesce,
    xml::{PARAGRAPH_ORDER, RUN_ORDER, set_child},
};
use crate::model::{Align, CharStyle, Para, ParaProps, RunProps, Span, SpanKind};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CharFormat {
    Bold(bool),
    Italic(bool),
    Underline(bool),
    Strike(bool),
    /// 포인트 크기.
    Size(f32),
    Color(u32),
    /// 노란 형광펜.
    Highlight(bool),
}

const HIGHLIGHT: u32 = 0xffff00;

impl CharFormat {
    fn apply(self, props: &RunProps) -> Rc<RunProps> {
        let mut xml = props.xml.clone();
        let mut style = props.style.clone();
        let mut set = |name: &str, element: Option<String>| {
            xml = set_child(&xml, "rPr", name, element.as_deref(), RUN_ORDER);
        };
        // 스타일에서 물려받은 서식도 끌 수 있도록 끌 때는 명시적으로 쓴다.
        let toggle = |name: &str, on: bool| {
            Some(if on {
                format!("<w:{name}/>")
            } else {
                format!(r#"<w:{name} w:val="0"/>"#)
            })
        };
        match self {
            Self::Bold(on) => {
                style.bold = on;
                set("b", toggle("b", on));
                set("bCs", toggle("bCs", on));
            }
            Self::Italic(on) => {
                style.italic = on;
                set("i", toggle("i", on));
                set("iCs", toggle("iCs", on));
            }
            Self::Underline(on) => {
                style.underline = on;
                let value = if on { "single" } else { "none" };
                set("u", Some(format!(r#"<w:u w:val="{value}"/>"#)));
            }
            Self::Strike(on) => {
                style.strike = on;
                set("strike", toggle("strike", on));
                set("dstrike", None);
            }
            Self::Size(points) => {
                let half = (points * 2.).round().clamp(2., 800.);
                style.size = half / 2. * 96. / 72.;
                set("sz", Some(format!(r#"<w:sz w:val="{half}"/>"#)));
                set("szCs", Some(format!(r#"<w:szCs w:val="{half}"/>"#)));
            }
            Self::Color(color) => {
                style.color = color;
                set("color", Some(format!(r#"<w:color w:val="{color:06X}"/>"#)));
            }
            Self::Highlight(on) => {
                style.background = on.then_some(HIGHLIGHT);
                let value = if on { "yellow" } else { "none" };
                set(
                    "highlight",
                    Some(format!(r#"<w:highlight w:val="{value}"/>"#)),
                );
                if !on {
                    set("shd", None);
                }
            }
        }
        Rc::new(RunProps { xml, style })
    }
}

/// 같은 원본 서식은 바꾼 결과도 공유한다.
#[derive(Default)]
struct Converted(Vec<(Rc<RunProps>, Rc<RunProps>)>);

impl Converted {
    fn get(&mut self, props: &Rc<RunProps>, format: CharFormat) -> Rc<RunProps> {
        if let Some((_, to)) = self.0.iter().find(|(from, _)| Rc::ptr_eq(from, props)) {
            return to.clone();
        }
        let to = format.apply(props);
        self.0.push((props.clone(), to.clone()));
        to
    }
}

/// 문단의 `from..to` 글자에 서식을 입힌다.
fn format_spans(para: &mut Para, from: usize, to: usize, format: CharFormat, done: &mut Converted) {
    let mut spans = Vec::with_capacity(para.spans.len() + 2);
    let mut position = 0;
    for span in para.spans.drain(..) {
        let end = position + span.len;
        let (start, stop) = (from.clamp(position, end), to.clamp(position, end));
        match &span.kind {
            SpanKind::Text(props) if start < stop => {
                let changed = done.get(props, format);
                for (length, props) in [
                    (start - position, props.clone()),
                    (stop - start, changed),
                    (end - stop, props.clone()),
                ] {
                    if length > 0 {
                        spans.push(Span {
                            len: length,
                            kind: SpanKind::Text(props),
                            wrappers: span.wrappers.clone(),
                        });
                    }
                }
            }
            _ => spans.push(span),
        }
        position = end;
    }
    coalesce(&mut spans);
    para.spans = spans;
}

/// 문단 끝 기호의 서식. 빈 줄의 높이와 새로 입력할 글자에 쓰인다.
fn format_mark(para: &mut Para, format: CharFormat) {
    let mark = format.apply(&para.props.mark);
    para.props = Rc::new(ParaProps {
        xml: set_child(
            &para.props.xml,
            "pPr",
            "rPr",
            Some(&mark.xml),
            PARAGRAPH_ORDER,
        ),
        style: para.props.style.clone(),
        mark,
    });
}

impl Document {
    /// 선택한 글자의 서식. 켜고 끄는 항목은 모두 켜져 있을 때만 참이다.
    pub fn char_state(&self) -> CharStyle {
        if let Some(props) = &self.pending {
            return props.style.clone();
        }
        let range = self.selection.range();
        if range.is_empty() {
            return self.insertion_props().style.clone();
        }
        let mut state: Option<CharStyle> = None;
        let mut start = 0;
        for (line, para) in self.text.split('\n').zip(&self.paragraphs) {
            let mut position = start;
            for span in &para.spans {
                let end = position + span.len;
                if let SpanKind::Text(props) = &span.kind
                    && position.max(range.start) < end.min(range.end)
                {
                    match &mut state {
                        None => state = Some(props.style.clone()),
                        Some(state) => {
                            state.bold &= props.style.bold;
                            state.italic &= props.style.italic;
                            state.underline &= props.style.underline;
                            state.strike &= props.style.strike;
                            state.background = state.background.and(props.style.background);
                        }
                    }
                }
                position = end;
            }
            start += line.len() + 1;
            if start > range.end {
                break;
            }
        }
        state.unwrap_or_else(|| self.insertion_props().style.clone())
    }

    /// 선택이 시작하는 문단의 정렬.
    pub fn alignment(&self) -> Align {
        let index = self.paragraph_index(self.selection.range().start);
        self.paragraphs[index].props.style.align
    }

    fn paragraph_index(&self, offset: usize) -> usize {
        self.text[..offset].matches('\n').count()
    }

    /// 커서 자리에 입력하면 쓰일 서식.
    fn insertion_props(&self) -> Rc<RunProps> {
        let offset = self.selection.range().start;
        let para = &self.paragraphs[self.paragraph_index(offset)];
        let local = offset - self.paragraph_at(offset).start;
        let mut position = 0;
        let mut found = None;
        // 앞 글자의 서식을 따르고, 문단 처음에서는 뒤 글자를 따른다.
        for span in &para.spans {
            if let SpanKind::Text(props) = &span.kind {
                if position < local || found.is_none() {
                    found = Some(props.clone());
                }
                if position + span.len >= local {
                    break;
                }
            }
            position += span.len;
        }
        found.unwrap_or_else(|| para.props.mark.clone())
    }

    /// 선택한 글자의 서식을 바꾼다. 선택이 없으면 다음에 입력할 글자에 적용한다.
    /// 바꿀 수 없는 위치라면 거짓.
    pub fn apply_char(&mut self, format: CharFormat) -> bool {
        self.unmark();
        let range = self.selection.range();
        let first = self.paragraph_index(range.start);
        if range.is_empty() {
            if self.paragraphs[first].locked {
                return false;
            }
            let base = self
                .pending
                .clone()
                .unwrap_or_else(|| self.insertion_props());
            let pending = format.apply(&base);
            if self.paragraph_at(range.start).is_empty() {
                let mut para = self.paragraphs[first].clone();
                format_mark(&mut para, format);
                self.replace_paragraphs(first, vec![para]);
            }
            self.pending = Some(pending);
            self.can_merge = false;
            return true;
        }

        let last = self.paragraph_index(range.end);
        let mut start = self.paragraph_at(range.start).start;
        let mut converted = Converted::default();
        let mut paragraphs = self.paragraphs[first..=last].to_vec();
        let lines = self.text[start..].split('\n');
        let mut editable = false;
        for (para, line) in paragraphs.iter_mut().zip(lines) {
            let end = start + line.len();
            if !para.locked {
                editable = true;
                let before = para.spans.len();
                let from = range.start.saturating_sub(start);
                let to = range.end.saturating_sub(start).min(line.len());
                let mark = range.end > end;
                if from < to || mark || before == 0 {
                    format_spans(para, from, to, format, &mut converted);
                    // 문단 끝까지 고른 경우에는 끝 기호의 서식도 바꾼다.
                    if mark || line.is_empty() {
                        format_mark(para, format);
                    }
                    para.source = None;
                }
            }
            start = end + 1;
        }
        if editable {
            self.replace_paragraphs(first, paragraphs);
        }
        editable
    }

    /// 선택에 걸친 문단들의 정렬을 바꾼다.
    pub fn apply_alignment(&mut self, align: Align) -> bool {
        self.unmark();
        let range = self.selection.range();
        let first = self.paragraph_index(range.start);
        let mut last = self.paragraph_index(range.end);
        // 다음 문단의 맨 앞에서 끝나는 선택은 그 문단을 포함하지 않는다.
        if last > first && self.paragraph_at(range.end).start == range.end {
            last -= 1;
        }
        let value = match align {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        };
        let element = format!(r#"<w:jc w:val="{value}"/>"#);
        let mut paragraphs = self.paragraphs[first..=last].to_vec();
        let mut editable = false;
        for para in paragraphs.iter_mut().filter(|p| !p.locked) {
            editable = true;
            let mut style = para.props.style.clone();
            style.align = align;
            para.props = Rc::new(ParaProps {
                xml: set_child(
                    &para.props.xml,
                    "pPr",
                    "jc",
                    Some(&element),
                    PARAGRAPH_ORDER,
                ),
                style,
                mark: para.props.mark.clone(),
            });
            para.source = None;
        }
        if editable {
            self.replace_paragraphs(first, paragraphs);
        }
        editable
    }

    /// 글자는 그대로 두고 문단들을 바꾸는, 실행 취소할 수 있는 편집.
    fn replace_paragraphs(&mut self, first: usize, mut paragraphs: Vec<Para>) {
        for para in &mut paragraphs {
            if !para.locked {
                para.source = None;
            }
        }
        let old = first..first + paragraphs.len();
        let removed_paras = self.paragraphs[old.clone()].to_vec();
        self.paragraphs.splice(old, paragraphs.clone());
        self.undo.push(Edit {
            id: self.next_id,
            start: 0,
            removed: String::new(),
            inserted: String::new(),
            para: first,
            removed_paras,
            inserted_paras: paragraphs,
            before: self.selection,
            after: self.selection,
        });
        self.next_id += 1;
        self.redo.clear();
        self.can_merge = false;
        self.revision += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(doc: &Document, para: usize) -> Vec<(usize, bool)> {
        doc.paragraphs()[para]
            .spans
            .iter()
            .filter_map(|s| match &s.kind {
                SpanKind::Text(props) => Some((s.len, props.style.bold)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bold_splits_runs_and_can_be_undone() {
        let mut doc = Document::default();
        doc.replace(0..0, "abcdef\nghi");
        doc.select(2, 9);
        assert!(doc.apply_char(CharFormat::Bold(true)));
        assert_eq!(runs(&doc, 0), [(2, false), (4, true)]);
        assert_eq!(runs(&doc, 1), [(2, true), (1, false)]);
        assert!(doc.char_state().bold);
        doc.select(0, 9);
        assert!(!doc.char_state().bold);
        doc.undo();
        assert_eq!(runs(&doc, 0), [(6, false)]);
        doc.redo();
        assert_eq!(runs(&doc, 0), [(2, false), (4, true)]);
    }

    #[test]
    fn format_at_caret_applies_to_typed_text() {
        let mut doc = Document::default();
        doc.type_text(None, "ab");
        doc.apply_char(CharFormat::Bold(true));
        assert!(doc.char_state().bold);
        // 조합 중인 한글에도 이어진다.
        doc.compose(None, "ㅎ", None);
        doc.compose(None, "한", None);
        doc.type_text(None, "한");
        doc.type_text(None, "!");
        assert_eq!(runs(&doc, 0), [(2, false), (4, true)]);
        // 커서를 옮기면 예약한 서식은 사라진다.
        doc.apply_char(CharFormat::Bold(false));
        doc.select(1, 1);
        assert!(!doc.char_state().bold);
        doc.type_text(None, "x");
        assert_eq!(runs(&doc, 0), [(3, false), (4, true)]);
    }

    #[test]
    fn empty_paragraph_keeps_format() {
        let mut doc = Document::default();
        doc.apply_char(CharFormat::Size(20.));
        doc.select(0, 0);
        doc.type_text(None, "큰");
        assert!((doc.char_state().size - 20. * 96. / 72.).abs() < 0.01);
    }

    #[test]
    fn alignment_covers_selected_paragraphs() {
        let mut doc = Document::default();
        doc.replace(0..0, "a\nb\nc");
        doc.select(0, 4);
        doc.apply_alignment(Align::Center);
        let aligned: Vec<Align> = doc
            .paragraphs()
            .iter()
            .map(|p| p.props.style.align)
            .collect();
        assert_eq!(aligned, [Align::Center, Align::Center, Align::Left]);
    }
}
