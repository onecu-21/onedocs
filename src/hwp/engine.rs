//! rhwp 문서를 편집하는 엔진. 모든 호출에서 패닉을 잡아 오류로 바꾼다.
//!
//! 위치는 문단 안의 글자(유니코드 스칼라) 번호이며, 표 칸 안이면 칸까지의 경로를 가진다.

use std::panic::{AssertUnwindSafe, catch_unwind};

use rhwp::{
    DocumentCore,
    document_core::native_interaction::{
        NativeCaretRect, NativeCellPathEntry, NativeSelectionRect, NativeTextPosition,
        NativeTextSelection, NativeVerticalDirection,
    },
    model::{control::Control, paragraph::Paragraph},
};

pub type Pos = NativeTextPosition;
pub type Caret = NativeCaretRect;
pub type Rect = NativeSelectionRect;

/// 실행 취소로 되돌릴 수 있는 상태의 수. rhwp의 보관 한도(100)보다 작게 둔다.
const UNDO_LIMIT: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Hwp,
    Hwpx,
}

/// 실행 취소 목록의 한 칸: 그 상태를 담은 스냅샷과, 그때의 커서.
struct Saved {
    snapshot: u32,
    caret: Pos,
}

pub struct Engine {
    core: DocumentCore,
    pub format: Format,
    undo: Vec<Saved>,
    redo: Vec<Saved>,
}

fn guard<T>(call: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(call))
        .unwrap_or_else(|_| Err("한글 문서를 처리하다 오류가 났습니다".into()))
}

fn text<T, E: std::fmt::Display>(result: Result<T, E>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}

/// 한 문단 안에서의 글자 수.
pub fn length(text: &str) -> usize {
    text.chars().count()
}

/// 글자 번호를 문자열 안의 바이트 위치로.
pub fn byte_at(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(i, _)| i)
}

fn path_of(position: &Pos) -> Vec<(usize, usize, usize)> {
    position
        .cell_path
        .iter()
        .map(|e| (e.control as usize, e.cell as usize, e.paragraph as usize))
        .collect()
}

/// 위치를 다루는 도우미. 외부 타입이라 속성 대신 트레이트로 붙인다.
pub trait PosExt {
    fn leaf(&self) -> u32;
    fn with_leaf(&self, leaf: u32, offset: u32) -> Pos;
    fn same_container(&self, other: &Pos) -> bool;
    fn order(&self) -> (u32, u32);
}

impl PosExt for Pos {
    /// 같은 칸(또는 본문)에서의 문단 번호.
    fn leaf(&self) -> u32 {
        self.cell_path
            .last()
            .map_or(self.paragraph, |e| e.paragraph)
    }

    fn with_leaf(&self, leaf: u32, offset: u32) -> Pos {
        let mut next = self.clone();
        match next.cell_path.last_mut() {
            Some(entry) => entry.paragraph = leaf,
            None => next.paragraph = leaf,
        }
        next.scalar_offset = offset;
        next
    }

    /// 두 위치가 같은 본문 구역이거나 같은 표 칸에 있는지.
    fn same_container(&self, other: &Pos) -> bool {
        if self.section != other.section || self.cell_path.len() != other.cell_path.len() {
            return false;
        }
        if self.cell_path.is_empty() {
            return true;
        }
        let n = self.cell_path.len();
        self.paragraph == other.paragraph
            && self.cell_path[..n - 1] == other.cell_path[..n - 1]
            && (self.cell_path[n - 1].control, self.cell_path[n - 1].cell)
                == (other.cell_path[n - 1].control, other.cell_path[n - 1].cell)
    }

    /// 앞뒤를 가리는 순서 값.
    fn order(&self) -> (u32, u32) {
        (self.leaf(), self.scalar_offset)
    }
}

/// 이 문단을 지우거나 합치면 안 되는 개체(표, 그림 등)가 있는지.
fn has_object(paragraph: &Paragraph) -> bool {
    paragraph.controls.iter().any(|c| {
        matches!(
            c,
            Control::Table(_)
                | Control::Shape(_)
                | Control::Picture(_)
                | Control::Equation(_)
                | Control::Form(_)
                | Control::Footnote(_)
                | Control::Endnote(_)
        )
    })
}

impl Engine {
    pub fn open(bytes: &[u8], format: Format) -> Result<Self, String> {
        let core = catch_unwind(|| DocumentCore::from_bytes(bytes))
            .map_err(|_| "한글 문서를 해석하지 못했습니다".to_string())?
            .map_err(|error| format!("한글 문서를 읽지 못했습니다: {error}"))?;
        Ok(Self {
            core,
            format,
            undo: Vec::new(),
            redo: Vec::new(),
        })
    }

    pub fn page_count(&self) -> usize {
        self.core.page_count() as usize
    }

    /// 쪽마다의 (너비, 높이). 96 DPI 픽셀 단위.
    pub fn page_sizes(&self) -> Result<Vec<(f32, f32)>, String> {
        guard(|| {
            (0..self.core.page_count())
                .map(|page| {
                    let info = text(self.core.get_page_info_native(page))?;
                    let info: serde_json::Value = text(serde_json::from_str(&info))?;
                    let side = |name: &str| {
                        info.get(name)
                            .and_then(serde_json::Value::as_f64)
                            .map(|v| v as f32)
                            .ok_or_else(|| "쪽 크기를 읽지 못했습니다".to_string())
                    };
                    Ok((side("width")?, side("height")?))
                })
                .collect()
        })
    }

    pub fn svg(&self, page: usize) -> Result<String, String> {
        guard(|| {
            text(self.core.render_page_svg_layer_with_profile_native(
                page as u32,
                rhwp::paint::RenderProfile::Print,
            ))
        })
    }

    /// 저장할 파일의 내용과, 저장되지 않을 수 있는 내용의 수.
    pub fn export(&self) -> Result<(Vec<u8>, usize), String> {
        guard(|| match self.format {
            Format::Hwp => Ok((text(self.core.export_hwp_native())?, 0)),
            Format::Hwpx => {
                let saved = text(self.core.export_hwpx_native_with_report())?;
                let lost = saved.content_loss().len();
                Ok((saved.into_bytes(), lost))
            }
        })
    }

    // ---- 모델 읽기 ----

    fn paragraph(&self, position: &Pos) -> Result<&Paragraph, String> {
        let document = self.core.document();
        let mut paragraph = document
            .sections
            .get(position.section as usize)
            .and_then(|s| s.paragraphs.get(position.paragraph as usize))
            .ok_or("위치가 문서 밖입니다")?;
        for entry in &position.cell_path {
            let Some(Control::Table(table)) = paragraph.controls.get(entry.control as usize) else {
                return Err("표 칸을 찾지 못했습니다".into());
            };
            paragraph = table
                .cells
                .get(entry.cell as usize)
                .and_then(|c| c.paragraphs.get(entry.paragraph as usize))
                .ok_or("표 칸의 문단을 찾지 못했습니다")?;
        }
        Ok(paragraph)
    }

    /// 위치가 있는 문단의 글.
    pub fn text(&self, position: &Pos) -> Result<String, String> {
        guard(|| Ok(self.paragraph(position)?.text.clone()))
    }

    /// 같은 칸(또는 본문 구역)에 있는 문단 수.
    fn paragraph_count(&self, position: &Pos) -> Result<usize, String> {
        let document = self.core.document();
        let Some(first) = position.cell_path.first() else {
            return Ok(document
                .sections
                .get(position.section as usize)
                .ok_or("구역이 없습니다")?
                .paragraphs
                .len());
        };
        // 칸 안이면 마지막 항목을 뺀 위치의 칸을 찾는다.
        let mut parent = position.clone();
        let last = parent.cell_path.pop().ok_or("경로가 비었습니다")?;
        let _ = first;
        let holder = if parent.cell_path.is_empty() {
            document
                .sections
                .get(parent.section as usize)
                .and_then(|s| s.paragraphs.get(parent.paragraph as usize))
                .ok_or("위치가 문서 밖입니다")?
        } else {
            self.paragraph(&parent)?
        };
        let Some(Control::Table(table)) = holder.controls.get(last.control as usize) else {
            return Err("표를 찾지 못했습니다".into());
        };
        Ok(table
            .cells
            .get(last.cell as usize)
            .ok_or("칸을 찾지 못했습니다")?
            .paragraphs
            .len())
    }

    /// 이 문단이 글을 고칠 수 있는 문단인지. 아니면 이유를 돌려준다.
    pub fn check(&self, position: &Pos) -> Result<(), String> {
        guard(|| {
            text(self.core.check_native_interaction_support(position))
                .map_err(|_| "그림·각주가 글자처럼 들어 있는 문단은 아직 고칠 수 없습니다".into())
        })
    }

    // ---- 위치 조회 ----

    pub fn hit(&self, page: usize, x: f64, y: f64) -> Result<(Pos, Option<Caret>), String> {
        guard(|| {
            let hit = text(self.core.native_hit_test(page as u32, x, y))?;
            Ok((hit.position, hit.caret))
        })
    }

    pub fn caret(&self, position: &Pos) -> Result<Caret, String> {
        guard(|| text(self.core.native_caret_rect(position)))
    }

    pub fn selection(&self, anchor: &Pos, focus: &Pos) -> Result<Vec<Rect>, String> {
        guard(|| {
            text(self.core.native_selection_rects(&NativeTextSelection {
                anchor: anchor.clone(),
                focus: focus.clone(),
            }))
        })
    }

    /// 한 줄 위나 아래. 돌려주는 값은 (새 위치, 유지할 가로 위치).
    pub fn vertical(
        &self,
        from: &Pos,
        up: bool,
        preferred: Option<f64>,
    ) -> Result<(Pos, f64), String> {
        guard(|| {
            let direction = if up {
                NativeVerticalDirection::Up
            } else {
                NativeVerticalDirection::Down
            };
            let moved = text(self.core.native_move_vertical(from, direction, preferred))?;
            Ok((moved.position, moved.preferred_x))
        })
    }

    /// 줄의 처음이나 끝. 줄 안에서 가장 왼쪽(오른쪽)을 눌러 찾는다.
    pub fn line_end(&self, from: &Pos, caret: &Caret, end: bool) -> Result<Pos, String> {
        guard(|| {
            let y = caret.y + caret.height / 2.;
            let x = match (&caret.cell_bounds, end) {
                (Some(b), false) => b.x + 0.5,
                (Some(b), true) => b.x + b.width - 0.5,
                (None, false) => 0.,
                (None, true) => 100_000.,
            };
            let (position, _) = self.hit(caret.page as usize, x, y)?;
            // 다른 문단이 잡히면 원래 자리를 지킨다.
            if position.same_container(from) && position.leaf() == from.leaf() {
                Ok(position)
            } else {
                Ok(from.clone())
            }
        })
    }

    /// 글자 하나 왼쪽이나 오른쪽. 문단의 끝에서는 이웃한 문단으로 건너간다.
    pub fn step(&self, from: &Pos, forward: bool) -> Result<Pos, String> {
        guard(|| {
            let here = length(&self.paragraph(from)?.text) as u32;
            if forward && from.scalar_offset < here {
                return Ok(from.with_leaf(from.leaf(), from.scalar_offset + 1));
            }
            if !forward && from.scalar_offset > 0 {
                return Ok(from.with_leaf(from.leaf(), from.scalar_offset - 1));
            }
            let count = self.paragraph_count(from)? as u32;
            let mut leaf = from.leaf();
            loop {
                leaf = if forward {
                    leaf + 1
                } else {
                    match leaf.checked_sub(1) {
                        Some(leaf) => leaf,
                        None => return Ok(from.clone()),
                    }
                };
                if leaf >= count {
                    return Ok(from.clone());
                }
                let candidate = from.with_leaf(leaf, 0);
                // 글을 고칠 수 없는 문단은 건너뛴다.
                if self.check(&candidate).is_ok() {
                    let length = length(&self.paragraph(&candidate)?.text) as u32;
                    return Ok(from.with_leaf(leaf, if forward { 0 } else { length }));
                }
            }
        })
    }

    /// 칸(본문)의 처음과 끝.
    pub fn bounds(&self, from: &Pos) -> Result<(Pos, Pos), String> {
        guard(|| {
            let count = self.paragraph_count(from)? as u32;
            let last = from.with_leaf(count.saturating_sub(1), 0);
            let end = length(&self.paragraph(&last)?.text) as u32;
            Ok((from.with_leaf(0, 0), from.with_leaf(last.leaf(), end)))
        })
    }

    /// 선택한 글. 문단 사이는 줄바꿈으로 잇는다.
    pub fn selected_text(&self, a: &Pos, b: &Pos) -> Result<String, String> {
        guard(|| {
            let (start, end) = if a.order() <= b.order() {
                (a, b)
            } else {
                (b, a)
            };
            let mut out = Vec::new();
            for leaf in start.leaf()..=end.leaf() {
                let probe = start.with_leaf(leaf, 0);
                let paragraph = self.paragraph(&probe)?;
                let chars: Vec<char> = paragraph.text.chars().collect();
                let from = if leaf == start.leaf() {
                    start.scalar_offset as usize
                } else {
                    0
                };
                let to = if leaf == end.leaf() {
                    end.scalar_offset as usize
                } else {
                    chars.len()
                };
                out.push(
                    chars[from.min(chars.len())..to.min(chars.len())]
                        .iter()
                        .collect::<String>(),
                );
            }
            Ok(out.join("\n"))
        })
    }

    // ---- 고치기 ----

    /// 고치기 전에 호출해 되돌릴 자리를 만든다. `group`이면 앞의 것과 하나로 묶는다.
    pub fn checkpoint(&mut self, caret: &Pos, group: bool) -> Result<(), String> {
        self.redo.clear();
        if group && !self.undo.is_empty() {
            return Ok(());
        }
        let snapshot = self.core.save_snapshot_native();
        self.undo.push(Saved {
            snapshot,
            caret: caret.clone(),
        });
        if self.undo.len() > UNDO_LIMIT {
            let old = self.undo.remove(0);
            self.core.discard_snapshot_native(old.snapshot);
        }
        Ok(())
    }

    /// 방금 만든 되돌릴 자리를 버린다 (고치기가 실패했을 때).
    pub fn forget_checkpoint(&mut self) {
        if let Some(saved) = self.undo.pop() {
            self.core.discard_snapshot_native(saved.snapshot);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 되돌리거나 다시 실행한다. 돌아간 상태의 커서를 돌려준다.
    pub fn travel(&mut self, current: &Pos, undo: bool) -> Result<Option<Pos>, String> {
        let next = if undo {
            self.undo.pop()
        } else {
            self.redo.pop()
        };
        let Some(next) = next else {
            return Ok(None);
        };
        // 반대 방향으로 돌아올 수 있도록 지금 상태를 보관한다.
        let here = self.core.save_snapshot_native();
        let result = guard(|| text(self.core.restore_snapshot_native(next.snapshot)));
        self.core.discard_snapshot_native(next.snapshot);
        let opposite = if undo { &mut self.redo } else { &mut self.undo };
        match result {
            Ok(_) => {
                opposite.push(Saved {
                    snapshot: here,
                    caret: current.clone(),
                });
                Ok(Some(next.caret))
            }
            Err(error) => {
                self.core.discard_snapshot_native(here);
                Err(error)
            }
        }
    }

    /// 위치에 글을 넣고, 넣은 글 끝의 위치를 돌려준다. 줄바꿈은 문단을 나눈다.
    pub fn insert(&mut self, at: &Pos, content: &str) -> Result<Pos, String> {
        let content = content.replace("\r\n", "\n").replace('\r', "\n");
        let mut position = at.clone();
        for (index, line) in content.split('\n').enumerate() {
            if index > 0 {
                position = self.split(&position)?;
            }
            if !line.is_empty() {
                position = self.insert_line(&position, line)?;
            }
        }
        Ok(position)
    }

    fn insert_line(&mut self, at: &Pos, line: &str) -> Result<Pos, String> {
        self.check(at)?;
        guard(|| {
            let (section, offset) = (at.section as usize, at.scalar_offset as usize);
            if at.cell_path.is_empty() {
                text(
                    self.core
                        .insert_text_native(section, at.paragraph as usize, offset, line),
                )?;
            } else {
                text(self.core.insert_text_in_cell_by_path(
                    section,
                    at.paragraph as usize,
                    &path_of(at),
                    offset,
                    line,
                ))?;
            }
            Ok(at.with_leaf(at.leaf(), at.scalar_offset + length(line) as u32))
        })
    }

    /// 문단을 나누고 새 문단의 처음 위치를 돌려준다.
    pub fn split(&mut self, at: &Pos) -> Result<Pos, String> {
        self.check(at)?;
        guard(|| {
            let (section, offset) = (at.section as usize, at.scalar_offset as usize);
            if at.cell_path.is_empty() {
                text(self.core.split_paragraph_native(
                    section,
                    at.paragraph as usize,
                    offset,
                    None,
                ))?;
            } else {
                text(self.core.split_paragraph_in_cell_by_path(
                    section,
                    at.paragraph as usize,
                    &path_of(at),
                    offset,
                    None,
                ))?;
            }
            Ok(at.with_leaf(at.leaf() + 1, 0))
        })
    }

    /// 앞 문단에 합치고, 합쳐진 자리의 위치를 돌려준다.
    fn merge_up(&mut self, at: &Pos) -> Result<Pos, String> {
        let leaf = at.leaf();
        if leaf == 0 {
            return Ok(at.clone());
        }
        let previous = at.with_leaf(leaf - 1, 0);
        if has_object(self.paragraph(&previous)?) || has_object(self.paragraph(at)?) {
            return Err("표나 그림이 있는 문단과는 합칠 수 없습니다".into());
        }
        self.check(&previous)?;
        self.check(at)?;
        guard(|| {
            let joined = length(&self.paragraph(&previous)?.text) as u32;
            if at.cell_path.is_empty() {
                text(
                    self.core
                        .merge_paragraph_native(at.section as usize, at.paragraph as usize),
                )?;
            } else {
                text(self.core.merge_paragraph_in_cell_by_path(
                    at.section as usize,
                    at.paragraph as usize,
                    &path_of(at),
                ))?;
            }
            Ok(at.with_leaf(leaf - 1, joined))
        })
    }

    /// 선택한 범위를 지우고 그 자리의 위치를 돌려준다.
    pub fn delete_range(&mut self, a: &Pos, b: &Pos) -> Result<Pos, String> {
        if !a.same_container(b) {
            return Err("다른 칸에 걸친 선택은 지울 수 없습니다".into());
        }
        let (start, end) = if a.order() <= b.order() {
            (a, b)
        } else {
            (b, a)
        };
        if start == end {
            return Ok(start.clone());
        }
        self.check(start)?;
        self.check(end)?;
        for leaf in start.leaf()..=end.leaf() {
            if leaf != start.leaf() || leaf != end.leaf() {
                let paragraph = self.paragraph(&start.with_leaf(leaf, 0))?;
                if has_object(paragraph) {
                    return Err("표나 그림이 있는 문단이 걸쳐 있어 지울 수 없습니다".into());
                }
            }
        }
        guard(|| {
            let section = start.section as usize;
            if start.leaf() == end.leaf() {
                let count = (end.scalar_offset - start.scalar_offset) as usize;
                let offset = start.scalar_offset as usize;
                if start.cell_path.is_empty() {
                    text(self.core.delete_text_native(
                        section,
                        start.paragraph as usize,
                        offset,
                        count,
                    ))?;
                } else {
                    text(self.core.delete_text_in_cell_by_path(
                        section,
                        start.paragraph as usize,
                        &path_of(start),
                        offset,
                        count,
                    ))?;
                }
            } else if start.cell_path.is_empty() {
                text(self.core.delete_range_native(
                    section,
                    start.paragraph as usize,
                    start.scalar_offset as usize,
                    end.paragraph as usize,
                    end.scalar_offset as usize,
                    None,
                ))?;
            } else {
                text(self.core.delete_range_in_cell_by_path(
                    section,
                    start.paragraph as usize,
                    &path_of(start),
                    start.leaf() as usize,
                    start.scalar_offset as usize,
                    end.leaf() as usize,
                    end.scalar_offset as usize,
                ))?;
            }
            Ok(start.clone())
        })
    }

    /// Backspace나 Delete 한 번. 문단 경계에서는 문단을 합친다.
    pub fn erase(&mut self, at: &Pos, forward: bool) -> Result<Pos, String> {
        let here = length(&self.paragraph(at)?.text) as u32;
        if forward {
            if at.scalar_offset < here {
                return self.delete_range(at, &at.with_leaf(at.leaf(), at.scalar_offset + 1));
            }
            let next = at.with_leaf(at.leaf() + 1, 0);
            if self.paragraph(&next).is_err() {
                return Ok(at.clone());
            }
            let merged = self.merge_up(&next)?;
            Ok(at.with_leaf(merged.leaf(), merged.scalar_offset))
        } else {
            if at.scalar_offset > 0 {
                return self.delete_range(at, &at.with_leaf(at.leaf(), at.scalar_offset - 1));
            }
            self.merge_up(at)
        }
    }

    /// 칸(본문)의 처음 문단 위치. 열자마자 커서를 둘 곳으로 쓴다.
    pub fn first_position(&self) -> Option<Pos> {
        let sections = self.core.document().sections.len();
        for section in 0..sections {
            let paragraphs = self.core.document().sections[section].paragraphs.len();
            for paragraph in 0..paragraphs {
                let position = Pos {
                    section: section as u32,
                    paragraph: paragraph as u32,
                    scalar_offset: 0,
                    cell_path: Vec::<NativeCellPathEntry>::new(),
                };
                if self.check(&position).is_ok() && self.caret(&position).is_ok() {
                    return Some(position);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
