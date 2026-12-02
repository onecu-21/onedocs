//! 쪽 목록 편집: 선택, 이동, 회전, 삭제와 실행 취소. 화면과 무관하다.

use std::collections::{BTreeMap, BTreeSet};

use lopdf::ObjectId;

use super::{annot::Mark, edit::PageRef, forms::Values};

/// 실행 취소로 되돌리는 상태.
struct Snapshot {
    list: Vec<PageRef>,
    selected: BTreeSet<usize>,
    marks: Vec<Mark>,
    values: Filled,
}

/// 원본 파일별로 채운 양식 값.
pub type Filled = BTreeMap<usize, Values>;

#[derive(Default)]
pub struct Pages {
    pub list: Vec<PageRef>,
    /// 고른 쪽의 위치.
    pub selected: BTreeSet<usize>,
    /// 새로 단 주석.
    pub marks: Vec<Mark>,
    pub values: Filled,
    next_id: u64,
    /// Shift 선택의 기준.
    anchor: usize,
    /// 마지막으로 저장한 구성.
    saved: (Vec<PageRef>, Vec<Mark>, Filled),
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Pages {
    pub fn new(list: Vec<PageRef>) -> Self {
        Self {
            saved: (list.clone(), Vec::new(), Filled::new()),
            list,
            ..Self::default()
        }
    }

    pub fn is_modified(&self) -> bool {
        self.list != self.saved.0 || self.marks != self.saved.1 || self.values != self.saved.2
    }

    pub fn mark_saved(&mut self, list: Vec<PageRef>, marks: Vec<Mark>, values: Filled) {
        self.saved = (list, marks, values);
    }

    /// 양식 칸의 값을 바꾼다. `current`는 지금 보이는 값이다.
    pub fn set_value(&mut self, source: usize, field: ObjectId, current: &str, value: String) {
        if current != value {
            self.remember();
            self.values.entry(source).or_default().insert(field, value);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            list: self.list.clone(),
            selected: self.selected.clone(),
            marks: self.marks.clone(),
            values: self.values.clone(),
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.list = snapshot.list;
        self.selected = snapshot.selected;
        self.marks = snapshot.marks;
        self.values = snapshot.values;
    }

    /// 지금 상태를 되돌릴 수 있게 남긴다.
    fn remember(&mut self) {
        let snapshot = self.snapshot();
        self.undo.push(snapshot);
        self.redo.clear();
    }

    /// 주석을 더하고 번호를 돌려준다.
    pub fn add_mark(&mut self, mut mark: Mark) -> u64 {
        self.remember();
        self.next_id += 1;
        mark.id = self.next_id;
        self.marks.push(mark);
        self.next_id
    }

    /// 주석 여러 개를 한 번에 더한다. 실행 취소도 한 번에 된다.
    pub fn add_marks(&mut self, marks: Vec<Mark>) {
        if marks.is_empty() {
            return;
        }
        self.remember();
        for mut mark in marks {
            self.next_id += 1;
            mark.id = self.next_id;
            self.marks.push(mark);
        }
    }

    /// 같은 번호의 주석을 바꾼다. 달라지지 않으면 아무것도 하지 않는다.
    pub fn replace_mark(&mut self, mark: Mark) {
        if let Some(index) = self.marks.iter().position(|m| m.id == mark.id)
            && self.marks[index] != mark
        {
            self.remember();
            self.marks[index] = mark;
        }
    }

    pub fn remove_mark(&mut self, id: u64) {
        if self.marks.iter().any(|m| m.id == id) {
            self.remember();
            self.marks.retain(|m| m.id != id);
        }
    }

    /// 마우스 선택. `toggle`은 Ctrl, `range`는 Shift.
    pub fn click(&mut self, index: usize, toggle: bool, range: bool) {
        if index >= self.list.len() {
            return;
        }
        if range {
            let (from, to) = (self.anchor.min(index), self.anchor.max(index));
            if !toggle {
                self.selected.clear();
            }
            self.selected.extend(from..=to);
            return;
        }
        if toggle {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
        } else {
            self.selected = BTreeSet::from([index]);
        }
        self.anchor = index;
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.list.len()).collect();
    }

    /// 선택한 쪽들.
    pub fn chosen(&self) -> Vec<PageRef> {
        self.selected.iter().map(|&i| self.list[i]).collect()
    }

    fn change(&mut self, list: Vec<PageRef>, selected: BTreeSet<usize>) {
        if list != self.list {
            self.remember();
            self.list = list;
        }
        self.selected = selected;
    }

    /// 시계 방향으로 `quarters`번 돌린다.
    pub fn rotate(&mut self, quarters: u8) {
        let mut list = self.list.clone();
        for &index in &self.selected {
            list[index].turn = (list[index].turn + quarters) % 4;
        }
        self.change(list, self.selected.clone());
    }

    /// 모든 쪽을 지울 수는 없다.
    pub fn delete(&mut self) -> bool {
        if self.selected.is_empty() || self.selected.len() >= self.list.len() {
            return false;
        }
        let list = self
            .list
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.selected.contains(i))
            .map(|(_, &p)| p)
            .collect();
        self.change(list, BTreeSet::new());
        true
    }

    /// 선택한 쪽들을 모아, 지금 목록의 `at` 위치 앞으로 옮긴다.
    pub fn move_to(&mut self, at: usize) {
        if self.selected.is_empty() {
            return;
        }
        let at = at.min(self.list.len());
        let moving = self.chosen();
        let mut list: Vec<PageRef> = Vec::with_capacity(self.list.len());
        let mut start = 0;
        for (index, &page) in self.list.iter().enumerate() {
            if index == at {
                start = list.len();
                list.extend(&moving);
            }
            if !self.selected.contains(&index) {
                list.push(page);
            }
        }
        if at == self.list.len() {
            start = list.len();
            list.extend(&moving);
        }
        self.change(list, (start..start + moving.len()).collect());
    }

    /// 선택한 쪽들을 한 칸 앞이나 뒤로 옮긴다.
    pub fn nudge(&mut self, forward: bool) {
        let (Some(&first), Some(&last)) = (self.selected.first(), self.selected.last()) else {
            return;
        };
        if forward {
            self.move_to(last + 2);
        } else {
            self.move_to(first.saturating_sub(1));
        }
    }

    /// 다른 파일의 쪽들을 `at` 위치에 넣고 선택한다.
    pub fn insert(&mut self, at: usize, pages: Vec<PageRef>) {
        let at = at.min(self.list.len());
        let mut list = self.list.clone();
        let selected = (at..at + pages.len()).collect();
        list.splice(at..at, pages);
        self.change(list, selected);
    }

    pub fn undo(&mut self) {
        if let Some(previous) = self.undo.pop() {
            let current = self.snapshot();
            self.redo.push(current);
            self.restore(previous);
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let current = self.snapshot();
            self.undo.push(current);
            self.restore(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(count: usize) -> Pages {
        Pages::new(
            (0..count)
                .map(|page| PageRef {
                    source: 0,
                    page,
                    turn: 0,
                })
                .collect(),
        )
    }

    fn order(pages: &Pages) -> Vec<usize> {
        pages.list.iter().map(|p| p.page).collect()
    }

    #[test]
    fn moves_selected_pages_together() {
        let mut p = pages(5);
        p.click(1, false, false);
        p.click(3, true, false);
        p.move_to(5);
        assert_eq!(order(&p), [0, 2, 4, 1, 3]);
        assert_eq!(p.selected, BTreeSet::from([3, 4]));
        p.move_to(0);
        assert_eq!(order(&p), [1, 3, 0, 2, 4]);
        p.nudge(true);
        assert_eq!(order(&p), [0, 1, 3, 2, 4]);
        p.nudge(false);
        assert_eq!(order(&p), [1, 3, 0, 2, 4]);
        p.undo();
        assert_eq!(order(&p), [0, 1, 3, 2, 4]);
        p.redo();
        assert_eq!(order(&p), [1, 3, 0, 2, 4]);
    }

    #[test]
    fn delete_keeps_at_least_one_page_and_tracks_changes() {
        let mut p = pages(3);
        p.select_all();
        assert!(!p.delete());
        p.click(0, false, false);
        p.click(1, false, true);
        assert!(p.delete());
        assert_eq!(order(&p), [2]);
        assert!(p.is_modified());
        p.undo();
        assert!(!p.is_modified());
    }

    #[test]
    fn rotation_wraps_and_inserting_selects() {
        let mut p = pages(2);
        p.click(0, false, false);
        p.rotate(3);
        p.rotate(1);
        assert!(!p.is_modified());
        p.insert(
            1,
            vec![PageRef {
                source: 1,
                page: 0,
                turn: 0,
            }],
        );
        assert_eq!(p.selected, BTreeSet::from([1]));
        assert_eq!(p.list.len(), 3);
    }

    #[test]
    fn several_marks_are_added_and_undone_together() {
        use crate::pdf::annot::Kind;
        let mut p = pages(1);
        let line = |y: f32| Mark {
            id: 0,
            source: 0,
            page: 0,
            kind: Kind::Highlight([0., y, 10., 12.]),
        };
        p.add_marks(Vec::new());
        assert!(!p.is_modified());
        p.add_marks(vec![line(0.), line(20.), line(40.)]);
        let ids: Vec<u64> = p.marks.iter().map(|m| m.id).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids[0] != ids[1] && ids[1] != ids[2]);
        p.undo();
        assert!(p.marks.is_empty());
        p.redo();
        assert_eq!(p.marks.len(), 3);
    }

    #[test]
    fn marks_share_undo_history_with_pages() {
        use crate::pdf::annot::Kind;
        let mut p = pages(2);
        let id = p.add_mark(Mark {
            id: 0,
            source: 0,
            page: 0,
            kind: Kind::Highlight([0., 0., 1., 1.]),
        });
        p.click(1, false, false);
        p.rotate(1);
        assert!(p.is_modified());
        p.remove_mark(id);
        assert!(p.marks.is_empty());
        p.undo();
        p.undo();
        assert_eq!(p.marks.len(), 1);
        p.undo();
        assert!(!p.is_modified() && p.marks.is_empty());
        p.redo();
        assert_eq!(p.marks[0].id, id);
    }
}
