//! 문단 하나를 주어진 너비의 줄들로 나눈다.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
};

use gpui::{
    FontStyle, FontWeight, Pixels, ShapedLine, SharedString, StrikethroughStyle, TextRun,
    UnderlineStyle, Window, font, point, px, rgb,
};

use super::{Row, Segment, TextStyle, lists::Counters};
use crate::{
    docx::styles::Numbering,
    model::{Align, CharStyle, Flow, LINE_BREAK, Object, Para, SpanKind},
};

const FALLBACK_FONT: &str = "Malgun Gothic";
/// 글머리 기호가 있는데 내어쓰기가 없을 때 쓰는 폭.
const LABEL_WIDTH: f32 = 24.0;
/// 개체 설명의 글자 크기.
const OBJECT_FONT: f32 = 12.0;

/// 같은 서식이 이어지는 구간. 위치는 문단 안의 바이트 오프셋.
struct Run {
    range: Range<usize>,
    style: CharStyle,
    marked: bool,
    object: Option<Rc<Object>>,
    atom: bool,
    flow: Flow,
}

/// 한 번에 모양을 만드는 조각.
struct Piece {
    range: Range<usize>,
    script: i8,
    size: f32,
    line: ShapedLine,
    styles: Vec<TextStyle>,
    width: Pixels,
    /// 개체와 화면에 그릴 높이.
    object: Option<(Rc<Object>, f32)>,
}

/// 아직 모양을 만들지 않은 조각: (범위, 첨자, 크기, 글자 구간, 서식)
type Group = (Range<usize>, i8, f32, Vec<TextRun>, Vec<TextStyle>);

/// 배치한 줄. `row.origin.y`는 아직 0이다.
pub struct Line {
    pub row: Row,
    /// 이 줄 뒤에서 단이나 쪽을 넘긴다.
    pub flow: Flow,
}

pub struct Context<'a> {
    pub window: &'a Window,
    pub fonts: &'a HashSet<String>,
    pub numbering: &'a Numbering,
}

impl Context<'_> {
    /// 설치되어 있으면 지정한 글꼴, 아니면 대체 글꼴.
    fn family<'s>(&self, style: &'s CharStyle) -> &'s str {
        style
            .font
            .as_deref()
            .filter(|name| self.fonts.contains(*name))
            .unwrap_or(FALLBACK_FONT)
    }

    fn text_style(&self, len: usize, size: f32, style: &CharStyle) -> TextStyle {
        TextStyle {
            len,
            family: self.family(style).to_string(),
            size,
            style: style.clone(),
            atom: false,
            flow: Flow::Continue,
        }
    }

    fn text_run(&self, len: usize, style: &CharStyle, marked: bool) -> TextRun {
        let mut face = font(SharedString::from(self.family(style).to_string()));
        if style.bold {
            face.weight = FontWeight::BOLD;
        }
        if style.italic {
            face.style = FontStyle::Italic;
        }
        let color = rgb(style.color).into();
        TextRun {
            len,
            font: face,
            color,
            background_color: style.background.map(|c| rgb(c).into()),
            underline: (style.underline || marked).then(|| UnderlineStyle {
                color: Some(color),
                thickness: px(1.),
                wavy: false,
            }),
            strikethrough: style.strike.then(|| StrikethroughStyle {
                color: Some(color),
                thickness: px(1.),
            }),
        }
    }

    fn shape_line(&self, text: &str, size: f32, runs: &[TextRun]) -> ShapedLine {
        self.window.text_system().shape_line(
            SharedString::from(text.to_string()),
            px(size),
            runs,
            None,
        )
    }

    /// 개체를 `max_width`에 맞춘 조각.
    fn object_piece(&self, range: Range<usize>, object: &Rc<Object>, max_width: f32) -> Piece {
        let label = if object.image.is_some() {
            String::new()
        } else {
            object.label.chars().take(120).collect()
        };
        let style = CharStyle {
            color: 0x475569,
            ..CharStyle::default()
        };
        let line = self.shape_line(
            &label,
            OBJECT_FONT,
            &[self.text_run(label.len(), &style, false)],
        );
        let wanted = if object.width > 0. {
            object.width
        } else {
            f32::from(line.width) + 16.
        };
        let width = wanted.min(max_width);
        let styles = vec![self.text_style(label.len(), OBJECT_FONT, &style)];
        Piece {
            range,
            script: 0,
            size: OBJECT_FONT,
            line,
            styles,
            width: px(width),
            object: Some((object.clone(), object.height * width / wanted)),
        }
    }

    /// `range`와 겹치는 구간들을 글자 크기별로 묶어 모양을 만든다.
    fn shape(&self, text: &str, runs: &[Run], range: Range<usize>, max_width: f32) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut group: Option<Group> = None;
        let finish = |group: &mut Option<Group>, pieces: &mut Vec<Piece>| {
            if let Some((range, script, size, runs, styles)) = group.take() {
                let line = self.shape_line(&text[range.clone()], size, &runs);
                pieces.push(Piece {
                    range,
                    script,
                    size,
                    width: line.width,
                    line,
                    styles,
                    object: None,
                });
            }
        };
        for run in runs {
            let start = run.range.start.max(range.start);
            let end = run.range.end.min(range.end);
            if start >= end {
                continue;
            }
            if let Some(object) = &run.object {
                finish(&mut group, &mut pieces);
                pieces.push(self.object_piece(start..end, object, max_width));
                continue;
            }
            let script = run.style.script;
            let size = run.style.size * if script == 0 { 1. } else { 0.65 };
            let text_run = self.text_run(end - start, &run.style, run.marked);
            let mut text_style = self.text_style(end - start, size, &run.style);
            text_style.atom = run.atom;
            text_style.flow = run.flow;
            match &mut group {
                Some(group) if group.1 == script && group.2 == size => {
                    group.0.end = end;
                    group.3.push(text_run);
                    group.4.push(text_style);
                }
                _ => {
                    finish(&mut group, &mut pieces);
                    group = Some((start..end, script, size, vec![text_run], vec![text_style]));
                }
            }
        }
        finish(&mut group, &mut pieces);
        pieces
    }

    /// 너비에 맞게 줄을 나눈 범위들.
    fn wrap(
        &self,
        text: &str,
        runs: &[Run],
        range: Range<usize>,
        first_width: f32,
        width: f32,
    ) -> Vec<Range<usize>> {
        // 글자 경계마다의 가로 위치.
        let mut edges: HashMap<usize, Pixels> = HashMap::from([(range.start, px(0.))]);
        let mut x = px(0.);
        for piece in self.shape(text, runs, range.clone(), width) {
            let part = piece.range.clone();
            for (index, ch) in text[part.clone()].char_indices() {
                let end = index + ch.len_utf8();
                let within = if piece.object.is_some() {
                    piece.width
                } else {
                    piece.line.x_for_index(end)
                };
                edges.insert(part.start + end, x + within);
            }
            x += piece.width;
        }

        let mut rows = Vec::new();
        let mut start = range.start;
        let mut opportunity = start;
        for (index, ch) in text[range.clone()].char_indices() {
            let at = range.start + index;
            let end = at + ch.len_utf8();
            if is_wide(ch) {
                opportunity = at;
            }
            loop {
                let available = px(if rows.is_empty() { first_width } else { width });
                let used = edges.get(&end).copied().unwrap_or(x)
                    - edges.get(&start).copied().unwrap_or(px(0.));
                // 반올림 오차로 꼭 맞는 개체가 넘어가지 않게 한다.
                if used <= available + px(0.5) || at <= start || ch == ' ' {
                    break;
                }
                let split = if opportunity > start { opportunity } else { at };
                rows.push(start..split);
                start = split;
            }
            if ch == ' ' || ch == '-' || is_wide(ch) {
                opportunity = end;
            }
        }
        rows.push(start..range.end);
        rows
    }

    /// 문단을 너비 `content`의 줄들로 나눈다. 가로 위치는 `content`의 왼쪽이 0이다.
    pub fn paragraph(
        &self,
        text: &str,
        para: &Para,
        paragraph_start: usize,
        marked: &Range<usize>,
        content: f32,
        counters: &mut Counters,
    ) -> Vec<Line> {
        let style = &para.props.style;
        let local_marked = marked.start.saturating_sub(paragraph_start)
            ..marked.end.saturating_sub(paragraph_start);
        let (shown, runs, flows) = display(text, para, local_marked);

        let mut indent = style.indent_left;
        let mut first_line = style.first_line;
        let label = style
            .list
            .and_then(|(id, level)| counters.label(self.numbering, id, level));
        if let Some((_, settings)) = &label {
            indent = settings.indent_left.unwrap_or(indent);
            first_line = settings.first_line.unwrap_or(first_line);
        }
        let width = (content - indent - style.indent_right).max(24.);
        // 목록은 첫 줄 들여쓰기 자리에 번호를 놓는다.
        let text_first_line = if label.is_some() { 0. } else { first_line };
        let first_width = (width - text_first_line).max(24.);

        // 강제 줄바꿈으로 먼저 나눈 뒤, 각 부분을 너비에 맞게 나눈다.
        let mut ranges = Vec::new();
        let mut start = 0;
        for hard in shown.split(LINE_BREAK) {
            let end = start + hard.len();
            let first = if ranges.is_empty() {
                first_width
            } else {
                width
            };
            let wrapped = self.wrap(&shown, &runs, start..end, first, width);
            let count = wrapped.len();
            ranges.extend(
                wrapped
                    .into_iter()
                    .enumerate()
                    .map(|(i, range)| (range, i + 1 < count)),
            );
            start = end + LINE_BREAK.len_utf8();
        }

        let count = ranges.len();
        ranges
            .into_iter()
            .enumerate()
            .map(|(index, (range, soft_wrapped))| {
                let available = if index == 0 { first_width } else { width };
                let pieces = self.shape(&shown, &runs, range.clone(), width);
                let mark_size = para.props.mark.style.size;
                let texts = || pieces.iter().filter(|p| p.object.is_none());
                let size = texts()
                    .map(|p| p.size)
                    .reduce(f32::max)
                    .unwrap_or(mark_size);
                let natural = texts()
                    .map(|p| f32::from(p.line.ascent + p.line.descent))
                    .fold(size * 1.4, f32::max);
                let text_height = style
                    .line_exact
                    .unwrap_or(natural * style.line_factor)
                    .max(4.);

                // GPUI는 글자를 줄 높이의 가운데에 놓으므로 기준선 위치를 계산해 맞춘다.
                let baseline = |line: &ShapedLine| {
                    (px(text_height) - line.ascent - line.descent) / 2. + line.ascent
                };
                let common = texts()
                    .map(|p| baseline(&p.line))
                    .reduce(Pixels::max)
                    .unwrap_or(px(text_height * 0.75));
                // 개체의 아래쪽을 기준선에 맞추고, 높으면 줄을 늘린다.
                let tallest = pieces
                    .iter()
                    .filter_map(|p| p.object.as_ref().map(|o| o.1))
                    .fold(0., f32::max);
                let push = (px(tallest) - common).max(px(0.));
                let height = px(text_height) + push;

                let mut x = px(0.);
                let segments: Vec<Segment> = pieces
                    .into_iter()
                    .map(|piece| {
                        let (rise, object) = match piece.object {
                            Some((object, h)) => (common + push - px(h), Some((object, px(h)))),
                            None => {
                                let shift = match piece.script {
                                    1 => -piece.size * 0.55,
                                    -1 => piece.size * 0.2,
                                    _ => 0.,
                                };
                                (common - baseline(&piece.line) + push + px(shift), None)
                            }
                        };
                        let segment = Segment {
                            range: piece.range.start - range.start..piece.range.end - range.start,
                            x,
                            rise,
                            width: piece.width,
                            line: piece.line,
                            styles: piece.styles,
                            object,
                        };
                        x += segment.width;
                        segment
                    })
                    .collect();

                let offset = if index == 0 { text_first_line } else { 0. };
                let slack = (px(available) - x).max(px(0.));
                let aligned = match style.align {
                    Align::Left => px(0.),
                    Align::Center => slack / 2.,
                    Align::Right => slack,
                };
                let label_style = label.as_ref().filter(|_| index == 0).map(|(text, _)| {
                    self.text_style(text.len(), mark_size, &para.props.mark.style)
                });
                let label = label.as_ref().filter(|_| index == 0).map(|(text, _)| {
                    let run = self.text_run(text.len(), &para.props.mark.style, false);
                    let line = self.shape_line(text, mark_size, &[run]);
                    let hang = if first_line < 0. {
                        first_line
                    } else {
                        -LABEL_WIDTH
                    };
                    (line, px(indent + hang) + aligned)
                });
                let flow = flows
                    .iter()
                    .find(|(at, _)| range.contains(at))
                    .map_or(Flow::Continue, |(_, flow)| *flow);
                Line {
                    flow,
                    row: Row {
                        range: paragraph_start + range.start..paragraph_start + range.end,
                        soft_wrapped,
                        segments,
                        origin: point(px(indent + offset) + aligned, px(0.)),
                        height,
                        text_height: px(text_height),
                        label,
                        label_style,
                        background: style.background.map(|c| (c, px(indent), px(width))),
                        border_top: style
                            .border_top
                            .filter(|_| index == 0)
                            .map(|c| (c, px(indent), px(width))),
                        border_bottom: style
                            .border_bottom
                            .filter(|_| index + 1 == count)
                            .map(|c| (c, px(indent), px(width))),
                        left: px(0.),
                        right: px(content),
                        cell: None,
                    },
                }
            })
            .collect()
    }
}

/// 글자 사이 어디서나 줄을 바꿀 수 있는 문자.
fn is_wide(ch: char) -> bool {
    matches!(ch, '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FF60}')
}

/// 화면에 그릴 문단 글자, 서식 구간, 흐름을 끊는 위치. 바이트 길이는 원문과 같다.
fn display(
    text: &str,
    para: &Para,
    marked: Range<usize>,
) -> (String, Vec<Run>, Vec<(usize, Flow)>) {
    let mut shown = text.replace('\t', " ");
    let mut runs = Vec::new();
    let mut flows = Vec::new();
    let mut position = 0;
    for span in &para.spans {
        let range = position..position + span.len;
        position = range.end;
        if span.len == 0 {
            continue;
        }
        let mut object = None;
        let mut atom = false;
        let mut span_flow = Flow::Continue;
        let style = match &span.kind {
            SpanKind::Text(props) => props.style.clone(),
            SpanKind::Atom {
                glyph,
                flow,
                object: found,
                ..
            } => {
                let mut buffer = [0; 4];
                shown.replace_range(range.clone(), glyph.encode_utf8(&mut buffer));
                if *flow != Flow::Continue {
                    flows.push((range.start, *flow));
                }
                object = found.clone();
                atom = true;
                span_flow = *flow;
                CharStyle {
                    background: Some(0xe2e8f0),
                    size: para.props.mark.style.size,
                    ..CharStyle::default()
                }
            }
            SpanKind::Marker(_) => continue,
        };
        if style.caps {
            shown[range.clone()].make_ascii_uppercase();
        }
        // IME 조합 중인 부분은 밑줄을 긋도록 나눈다.
        let start = marked.start.clamp(range.start, range.end);
        let end = marked.end.clamp(range.start, range.end);
        for (part, is_marked) in [
            (range.start..start, false),
            (start..end, true),
            (end..range.end, false),
        ] {
            if !part.is_empty() {
                runs.push(Run {
                    range: part,
                    style: style.clone(),
                    marked: is_marked,
                    object: object.clone(),
                    atom,
                    flow: span_flow,
                });
            }
        }
    }
    (shown, runs, flows)
}
