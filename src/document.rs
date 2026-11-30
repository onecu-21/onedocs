//! UI와 무관한 문서 모델: 내용, 서식 구간, 선택 영역, IME 조합 범위, 실행 취소.
//! 모든 위치는 UTF-8 바이트 오프셋이며, IME와 주고받을 때만 UTF-16으로 바꾼다.
//! `text`의 줄 하나가 `paragraphs`의 문단 하나에 대응한다.

mod format;
mod links;
mod xml;

use std::{ops::Range, rc::Rc};

pub use format::CharFormat;
pub use links::Link;

use unicode_segmentation::UnicodeSegmentation;

use crate::model::{ATOM, Para, ParaProps, RunProps, Span, SpanKind, Wrappers};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// 선택을 시작한 쪽.
    pub anchor: usize,
    /// 커서가 있는 쪽.
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

struct Edit {
    id: u64,
    start: usize,
    removed: String,
    inserted: String,
    /// 바뀐 첫 문단의 번호.
    para: usize,
    removed_paras: Vec<Para>,
    inserted_paras: Vec<Para>,
    before: Selection,
    after: Selection,
}

pub struct Document {
    text: String,
    paragraphs: Vec<Para>,
    selection: Selection,
    marked: Option<Range<usize>>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// 마지막 편집에 이어지는 타이핑을 합칠 수 있는지.
    can_merge: bool,
    revision: u64,
    next_id: u64,
    /// 저장했을 때의 마지막 편집 번호.
    saved: u64,
    /// 선택 없이 서식을 바꿨을 때, 다음에 입력할 글자의 서식.
    pending: Option<Rc<RunProps>>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(String::new(), vec![Para::default()])
    }
}

impl Document {
    /// `text`의 줄 수와 `paragraphs`의 길이는 같아야 한다.
    pub fn new(text: String, paragraphs: Vec<Para>) -> Self {
        debug_assert_eq!(text.split('\n').count(), paragraphs.len());
        Self {
            text,
            paragraphs,
            selection: Selection::default(),
            marked: None,
            undo: Vec::new(),
            redo: Vec::new(),
            can_merge: false,
            revision: 0,
            next_id: 1,
            saved: 0,
            pending: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn paragraphs(&self) -> &[Para] {
        &self.paragraphs
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// 클립보드에 넣을 선택 영역의 글자.
    pub fn selected_text(&self) -> String {
        self.text[self.selection.range()]
            .replace(ATOM, "")
            .replace(crate::model::LINE_BREAK, "\n")
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// 내용이나 조합 범위가 바뀔 때마다 증가한다.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_modified(&self) -> bool {
        self.undo.last().map_or(0, |edit| edit.id) != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.undo.last().map_or(0, |edit| edit.id);
        self.can_merge = false;
    }

    pub fn select(&mut self, anchor: usize, head: usize) {
        self.selection = Selection {
            anchor: self.clamp(anchor),
            head: self.clamp(head),
        };
        self.can_merge = false;
        self.pending = None;
        self.unmark();
    }

    pub fn unmark(&mut self) {
        if self.marked.take().is_some() {
            self.revision += 1;
        }
    }

    /// 타이핑. 앞선 타이핑과 하나의 실행 취소 단위로 합쳐진다.
    /// 편집할 수 없는 위치라면 거짓을 돌려준다.
    pub fn type_text(&mut self, range: Option<Range<usize>>, new_text: &str) -> bool {
        let range = self.target(range);
        let new_text = normalize(new_text);
        let end = range.start + new_text.len();
        let single_line = !new_text.contains('\n');
        let done = self.apply(range, new_text, Selection::caret(end), single_line);
        self.marked = None;
        self.can_merge = done && single_line;
        done
    }

    /// 붙여넣기, 삭제, 줄바꿈처럼 따로 실행 취소되어야 하는 편집.
    pub fn replace(&mut self, range: Range<usize>, new_text: &str) -> bool {
        let new_text = normalize(new_text);
        let end = range.start + new_text.len();
        let done = self.apply(range, new_text, Selection::caret(end), false);
        self.marked = None;
        self.can_merge = false;
        done
    }

    /// IME 조합 중인 글자를 넣는다. `selected`는 새 글자 안에서의 UTF-16 범위다.
    pub fn compose(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        selected: Option<Range<usize>>,
    ) -> bool {
        let range = self.target(range);
        let new_text = normalize(new_text);
        let start = range.start;
        let selection = match selected {
            Some(selected) => Selection {
                anchor: start + utf16_to_utf8(&new_text, selected.start),
                head: start + utf16_to_utf8(&new_text, selected.end),
            },
            None => Selection::caret(start + new_text.len()),
        };
        let marked = (!new_text.is_empty()).then(|| start..start + new_text.len());
        let done = self.apply(range, new_text, selection, true);
        self.marked = marked.filter(|_| done);
        self.can_merge = done;
        done
    }

    pub fn undo(&mut self) {
        let Some(edit) = self.undo.pop() else { return };
        self.text
            .replace_range(edit.start..edit.start + edit.inserted.len(), &edit.removed);
        self.paragraphs.splice(
            edit.para..edit.para + edit.inserted_paras.len(),
            edit.removed_paras.iter().cloned(),
        );
        self.selection = edit.before;
        self.redo.push(edit);
        self.after_history();
    }

    pub fn redo(&mut self) {
        let Some(edit) = self.redo.pop() else { return };
        self.text
            .replace_range(edit.start..edit.start + edit.removed.len(), &edit.inserted);
        self.paragraphs.splice(
            edit.para..edit.para + edit.removed_paras.len(),
            edit.inserted_paras.iter().cloned(),
        );
        self.selection = edit.after;
        self.undo.push(edit);
        self.after_history();
    }

    fn after_history(&mut self) {
        self.pending = None;
        self.marked = None;
        self.can_merge = false;
        self.revision += 1;
    }

    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.range())
    }

    fn apply(
        &mut self,
        range: Range<usize>,
        new_text: String,
        after: Selection,
        merge: bool,
    ) -> bool {
        let before = self.selection;
        let removed = self.text[range.clone()].to_string();
        self.revision += 1;
        if removed == new_text {
            self.selection = after;
            return true;
        }

        let first = self.text[..range.start].matches('\n').count();
        let last = first + removed.matches('\n').count();
        let first_start = self.paragraph_at(range.start).start;
        let last_start = self.paragraph_at(range.end).start;
        let old = &self.paragraphs[first..=last];
        let Some(new_paras) = splice_paragraphs(
            old,
            range.start - first_start,
            range.end - last_start,
            &new_text,
            self.pending.as_ref().filter(|_| range.is_empty()),
        ) else {
            return false;
        };

        let removed_paras = old.to_vec();
        self.pending = None;
        self.paragraphs.splice(first..=last, new_paras.clone());
        self.text.replace_range(range.clone(), &new_text);
        self.selection = after;
        self.redo.clear();

        // 직전에 넣은 글자의 끝부분을 이어 쓰거나 고치면 한 단위로 합친다.
        if merge
            && self.can_merge
            && removed_paras.len() == 1
            && new_paras.len() == 1
            && let Some(previous) = self.undo.last_mut()
            && previous.para == first
            && previous.inserted_paras.len() == 1
            && range.start >= previous.start
            && range.end == previous.start + previous.inserted.len()
        {
            previous.inserted.truncate(range.start - previous.start);
            previous.inserted.push_str(&new_text);
            previous.inserted_paras = new_paras;
            previous.after = after;
            return true;
        }
        self.undo.push(Edit {
            id: self.next_id,
            start: range.start,
            removed,
            inserted: new_text,
            para: first,
            removed_paras,
            inserted_paras: new_paras,
            before,
            after,
        });
        self.next_id += 1;
        true
    }

    fn clamp(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    pub fn previous_grapheme(&self, offset: usize) -> usize {
        self.text[..offset]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    pub fn next_grapheme(&self, offset: usize) -> usize {
        self.text[offset..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |g| offset + g.len())
    }

    pub fn previous_word(&self, offset: usize) -> usize {
        self.text[..offset]
            .split_word_bound_indices()
            .rev()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(0, |(index, _)| index)
    }

    pub fn next_word(&self, offset: usize) -> usize {
        self.text[offset..]
            .split_word_bound_indices()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(self.text.len(), |(index, word)| offset + index + word.len())
    }

    /// `offset`을 포함하는 단어(또는 공백 덩어리).
    pub fn word_at(&self, offset: usize) -> Range<usize> {
        let paragraph = self.paragraph_at(offset);
        let mut found = paragraph.start..paragraph.start;
        for (index, word) in self.text[paragraph.clone()].split_word_bound_indices() {
            let start = paragraph.start + index;
            if start > offset {
                break;
            }
            found = start..start + word.len();
        }
        found
    }

    /// `offset`이 속한 문단. 끝의 줄바꿈 문자는 포함하지 않는다.
    pub fn paragraph_at(&self, offset: usize) -> Range<usize> {
        let start = self.text[..offset].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |i| offset + i);
        start..end
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset].encode_utf16().count()
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        utf16_to_utf8(&self.text, range.start)..utf16_to_utf8(&self.text, range.end)
    }
}

/// 문단들에서 첫 문단의 `from`부터 마지막 문단의 `to`까지를 `new_text`로 바꾼다.
/// 편집할 수 없으면 `None`.
fn splice_paragraphs(
    old: &[Para],
    from: usize,
    to: usize,
    new_text: &str,
    format: Option<&Rc<RunProps>>,
) -> Option<Vec<Para>> {
    let merging = old.len() > 1;
    // 잠긴 블록은 건드리지 않고, 구역 나누기가 있는 문단은 합치지 않는다.
    // 표 칸처럼 서로 다른 곳에 있는 문단도 합치지 않는다.
    if old
        .iter()
        .any(|p| p.locked || (merging && (p.props.has_section() || !same_block(p, &old[0]))))
    {
        return None;
    }
    let first = &old[0];
    let last = &old[old.len() - 1];

    // 지워지는 범위 앞, 안(표식만), 뒤의 구간으로 나눈다.
    let mut head = Vec::new();
    let mut kept = Vec::new();
    let mut tail = Vec::new();
    let mut replaced: Option<(Rc<RunProps>, Wrappers)> = None;
    for (index, para) in old.iter().enumerate() {
        let is_first = index == 0;
        let is_last = index == old.len() - 1;
        let start = if is_first { from } else { 0 };
        let end = if is_last { to } else { usize::MAX };
        let mut position = 0;
        for span in &para.spans {
            let span_end = position + span.len;
            if span.len == 0 {
                // 표식: 커서 자리의 표식은 앞에 글자가 있으면 새 글자 뒤에 둔다.
                if is_first && (position < start || (position == start && start == 0)) {
                    head.push(span.clone());
                } else if is_last && position > end {
                    tail.push(span.clone());
                } else {
                    kept.push(span.clone());
                }
            } else {
                if is_first && position < start {
                    head.push(slice(span, span_end.min(start) - position));
                }
                if is_first
                    && replaced.is_none()
                    && position.max(start) < span_end.min(end)
                    && let SpanKind::Text(props) = &span.kind
                {
                    replaced = Some((props.clone(), span.wrappers.clone()));
                }
                if is_last && span_end > end {
                    tail.push(slice(span, span_end - position.max(end)));
                }
            }
            position = span_end;
        }
    }

    let (run_props, wrappers) = replaced.unwrap_or_else(|| {
        let left = head.iter().rev().find(|s| s.len > 0);
        let right = tail.iter().find(|s| s.len > 0);
        let props = [left, right]
            .into_iter()
            .flatten()
            .find_map(|s| match &s.kind {
                SpanKind::Text(props) => Some(props.clone()),
                _ => None,
            })
            .unwrap_or_else(|| first.props.mark.clone());
        // 양쪽에 공통인 감싸기만 이어받는다 (링크 바로 뒤의 글자는 링크가 아니다).
        let wrappers = match (left, right) {
            (Some(left), Some(right)) => left
                .wrappers
                .iter()
                .zip(&right.wrappers)
                .take_while(|(a, b)| Rc::ptr_eq(a, b))
                .map(|(a, _)| a.clone())
                .collect(),
            _ => Vec::new(),
        };
        (props, wrappers)
    });

    let run_props = format.cloned().unwrap_or(run_props);

    // 문단 전체를 지우면 남는 뒤쪽 문단의 속성을 따른다.
    let props = if merging && from == 0 && new_text.is_empty() {
        last.props.clone()
    } else {
        first.props.clone()
    };
    let pieces: Vec<&str> = new_text.split('\n').collect();
    let count = pieces.len();
    let mut result = Vec::with_capacity(count);
    for (index, piece) in pieces.iter().enumerate() {
        let mut spans = Vec::new();
        if index == 0 {
            spans.append(&mut head);
        }
        if !piece.is_empty() {
            spans.push(Span {
                len: piece.len(),
                kind: SpanKind::Text(run_props.clone()),
                wrappers: wrappers.clone(),
            });
        }
        if index == count - 1 {
            spans.append(&mut kept);
            if count > 1 {
                // 한 번만 있어야 하는 감싸기는 나뉜 뒤쪽에서 벗긴다.
                for span in &mut tail {
                    span.wrappers.retain(|w| w.splittable);
                }
            }
            spans.append(&mut tail);
        }
        coalesce(&mut spans);
        result.push(Para {
            spans,
            // 구역 나누기는 마지막 조각에만 남긴다.
            props: if index < count - 1 && props.has_section() {
                without_section(&props)
            } else {
                props.clone()
            },
            attrs: if index == 0 {
                first.attrs.clone()
            } else {
                "".into()
            },
            source: None,
            locked: false,
            block: first.block.clone(),
            leading: if index == 0 {
                old.iter().map(|p| p.leading.as_str()).collect()
            } else {
                String::new()
            },
            leading_depth: first.leading_depth,
        });
    }
    Some(result)
}

fn same_block(a: &Para, b: &Para) -> bool {
    a.block.len() == b.block.len() && a.block.iter().zip(&b.block).all(|(a, b)| Rc::ptr_eq(a, b))
}

fn slice(span: &Span, len: usize) -> Span {
    Span {
        len,
        ..span.clone()
    }
}

fn coalesce(spans: &mut Vec<Span>) {
    spans.dedup_by(|next, previous| {
        let same = matches!(
            (&previous.kind, &next.kind),
            (SpanKind::Text(a), SpanKind::Text(b)) if Rc::ptr_eq(a, b)
        ) && previous.wrappers.len() == next.wrappers.len()
            && previous
                .wrappers
                .iter()
                .zip(&next.wrappers)
                .all(|(a, b)| Rc::ptr_eq(a, b));
        if same {
            previous.len += next.len;
        }
        same
    });
}

fn without_section(props: &ParaProps) -> Rc<ParaProps> {
    let mut xml = props.xml.clone();
    if let Some(start) = xml.find("<w:sectPr") {
        let close = "</w:sectPr>";
        let end = match xml[start..].find(close) {
            Some(i) => start + i + close.len(),
            None => start + xml[start..].find("/>").map_or(0, |i| i + 2),
        };
        xml.replace_range(start..end, "");
    }
    Rc::new(ParaProps {
        xml,
        style: props.style.clone(),
        mark: props.mark.clone(),
    })
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        // XML에 넣을 수 없는 문자와 개체 자리 문자는 버린다.
        .filter(|&c| {
            (c >= ' ' || c == '\n' || c == '\t') && !matches!(c, ATOM | '\u{FFFE}' | '\u{FFFF}')
        })
        .collect()
}

fn utf16_to_utf8(text: &str, target: usize) -> usize {
    let mut utf16 = 0;
    for (index, ch) in text.char_indices() {
        if utf16 >= target {
            return index;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_composition_replaces_marked_text() {
        let mut doc = Document::default();
        for step in ["ㅎ", "하", "한"] {
            doc.compose(None, step, None);
        }
        assert_eq!(doc.text(), "한");
        assert_eq!(doc.marked(), Some(0..3));

        // 조합 확정 후 다음 글자 조합.
        doc.type_text(None, "한");
        doc.compose(None, "ㄱ", None);
        doc.compose(None, "글", None);
        doc.type_text(None, "글");
        assert_eq!(doc.text(), "한글");
        assert_eq!(doc.marked(), None);

        doc.undo();
        assert_eq!(doc.text(), "");
        doc.redo();
        assert_eq!(doc.text(), "한글");
        assert_eq!(doc.selection(), Selection::caret(6));
    }

    #[test]
    fn cursor_movement_splits_undo_steps() {
        let mut doc = Document::default();
        doc.type_text(None, "ab");
        doc.select(0, 0);
        doc.type_text(None, "c");
        assert_eq!(doc.text(), "cab");
        doc.undo();
        assert_eq!(doc.text(), "ab");
        doc.undo();
        assert_eq!(doc.text(), "");
    }

    #[test]
    fn undo_restores_replaced_selection() {
        let mut doc = Document::default();
        doc.replace(0..0, "hello world");
        doc.select(6, 11);
        doc.type_text(None, "러");
        doc.type_text(None, "스트");
        assert_eq!(doc.text(), "hello 러스트");
        doc.undo();
        assert_eq!(doc.text(), "hello world");
        assert_eq!(
            doc.selection(),
            Selection {
                anchor: 6,
                head: 11
            }
        );
    }

    #[test]
    fn paragraphs_follow_text_lines() {
        let mut doc = Document::default();
        doc.replace(0..0, "하나\n둘\n셋");
        assert_eq!(doc.paragraphs().len(), 3);
        doc.replace(3..11, "");
        assert_eq!(doc.text(), "하셋");
        assert_eq!(doc.paragraphs().len(), 1);
        let length: usize = doc.paragraphs()[0].spans.iter().map(|s| s.len).sum();
        assert_eq!(length, 6);
        doc.undo();
        assert_eq!(doc.paragraphs().len(), 3);
    }

    #[test]
    fn modified_state_tracks_saved_point() {
        let mut doc = Document::default();
        assert!(!doc.is_modified());
        doc.type_text(None, "a");
        assert!(doc.is_modified());
        doc.mark_saved();
        doc.type_text(None, "b");
        assert!(doc.is_modified());
        doc.undo();
        assert!(!doc.is_modified());
    }

    #[test]
    fn boundaries_and_utf16() {
        let mut doc = Document::default();
        doc.replace(0..0, "a😀 한글\r\n둘째");
        assert_eq!(doc.text(), "a😀 한글\n둘째");
        assert_eq!(doc.next_grapheme(1), 5);
        assert_eq!(doc.previous_grapheme(5), 1);
        assert_eq!(doc.offset_to_utf16(5), 3);
        assert_eq!(doc.range_from_utf16(&(1..3)), 1..5);
        assert_eq!(doc.word_at(9), 6..12);
        assert_eq!(doc.paragraph_at(16), 13..19);
        assert_eq!(doc.next_word(5), 12);
        assert_eq!(doc.previous_word(12), 6);
    }
}
