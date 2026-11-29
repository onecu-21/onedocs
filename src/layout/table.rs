//! 표를 행 단위의 묶음으로 배치한다.

use std::{ops::Range, rc::Rc};

use gpui::{Pixels, point, px};

use super::{Block, Source, rect};
use crate::model::{Borders, Edge, TablePart, Wrapper};

/// `from` 깊이부터 처음 나오는 표 요소.
fn find_part(
    block: &[Rc<Wrapper>],
    from: usize,
    matches: fn(&TablePart) -> bool,
) -> Option<(usize, &Rc<Wrapper>)> {
    block
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, w)| w.table.as_ref().is_some_and(matches))
}

fn is_table(part: &TablePart) -> bool {
    matches!(part, TablePart::Table { .. })
}

/// 같은 표 요소에 속한 문단 묶음. 앞은 (감싸기 깊이, 감싸기).
type Group = (Option<(usize, Rc<Wrapper>)>, Range<usize>);

/// `range`에서 같은 감싸기를 가진 연속 문단들로 나눈다.
fn group(
    source: &Source,
    range: Range<usize>,
    from: usize,
    matches: fn(&TablePart) -> bool,
) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for index in range {
        let found = find_part(&source.paragraphs[index].block, from, matches)
            .map(|(depth, wrapper)| (depth, wrapper.clone()));
        match groups.last_mut() {
            Some((previous, range))
                if match (previous.as_ref(), found.as_ref()) {
                    (Some(a), Some(b)) => Rc::ptr_eq(&a.1, &b.1),
                    (None, None) => true,
                    _ => false,
                } =>
            {
                range.end = index + 1;
            }
            _ => groups.push((found, index..index + 1)),
        }
    }
    groups
}

impl Source<'_, '_> {
    /// `depth` 깊이부터의 표를 반영해 문단들을 위에서 아래로 쌓는다. 쪽 나눔은 하지 않는다.
    pub fn stack(&mut self, range: Range<usize>, depth: usize, width: f32) -> Block {
        let mut result = Block::default();
        for (table, range) in group(self, range, depth, is_table) {
            match table {
                Some((depth, wrapper)) => {
                    for row in self.table(range, depth, &wrapper, width) {
                        let top = result.height;
                        result.append(row, px(0.), top);
                    }
                }
                None => {
                    for index in range {
                        let style = &self.paragraphs[index].props.style;
                        let (before, after) = (style.space_before, style.space_after);
                        result.height += px(before);
                        for line in self.lines(index, width) {
                            let mut row = line.row;
                            row.origin.y = result.height;
                            result.height += row.height;
                            result.rows.push(row);
                        }
                        result.height += px(after);
                    }
                }
            }
        }
        result
    }

    /// 표의 행마다 한 묶음. 가로 위치는 `available`의 왼쪽이 0이다.
    pub fn table(
        &mut self,
        range: Range<usize>,
        depth: usize,
        wrapper: &Rc<Wrapper>,
        available: f32,
    ) -> Vec<Block> {
        let Some(TablePart::Table {
            columns,
            borders,
            first_row,
            centered,
            margin_left,
            margin_right,
        }) = &wrapper.table
        else {
            return Vec::new();
        };
        let rows = group(self, range, depth + 1, |p| {
            matches!(p, TablePart::Row { .. })
        });
        let cells: Vec<_> = rows
            .iter()
            .map(|(row, range)| {
                let from = row.as_ref().map_or(depth + 1, |r| r.0 + 1);
                group(self, range.clone(), from, |p| {
                    matches!(p, TablePart::Cell { .. })
                })
            })
            .collect();
        let span_of = |cell: &Option<(usize, Rc<Wrapper>)>| match cell
            .as_ref()
            .and_then(|c| c.1.table.as_ref())
        {
            Some(TablePart::Cell { span, .. }) => *span,
            _ => 1,
        };

        // 격자 너비가 없으면 균등하게 나누고, 넘치면 비율대로 줄인다.
        let count = cells
            .iter()
            .map(|row| row.iter().map(|c| span_of(&c.0)).sum::<usize>())
            .max()
            .unwrap_or(1)
            .max(columns.len());
        let mut widths = columns.clone();
        widths.resize(count, 0.);
        if widths.iter().any(|&w| w <= 0.) {
            widths = vec![available / count as f32; count];
        }
        let total: f32 = widths.iter().sum();
        if total > available {
            widths.iter_mut().for_each(|w| *w *= available / total);
        }
        let total: f32 = widths.iter().sum();
        let table_left = if *centered {
            ((available - total) / 2.).max(0.)
        } else {
            0.
        };
        let key = Rc::as_ptr(wrapper) as usize;
        let row_count = rows.len();

        let mut result = Vec::new();
        for (row_index, ((row, _), row_cells)) in rows.iter().zip(cells).enumerate() {
            let min_height = match row.as_ref().and_then(|r| r.1.table.as_ref()) {
                Some(TablePart::Row { min_height }) => *min_height,
                _ => 0.,
            };
            let mut column = 0;
            let mut laid = Vec::new();
            for (cell, range) in row_cells {
                let span = span_of(&cell).min(count - column.min(count - 1));
                let x = table_left + widths[..column.min(count)].iter().sum::<f32>();
                let width: f32 = widths.iter().skip(column).take(span).sum();
                let inner = (width - margin_left - margin_right).max(24.);
                let from = cell.as_ref().map_or(depth + 1, |c| c.0 + 1);
                let content = self.stack(range, from, inner);
                laid.push((cell, column, span, x, width, content));
                column += span;
            }
            let height = laid
                .iter()
                .map(|c| c.5.height)
                .fold(px(min_height.max(8.)), Pixels::max)
                + px(2.);

            let mut block = Block {
                height,
                ..Block::default()
            };
            let mut lines = Vec::new();
            for (cell, column, span, x, width, mut content) in laid {
                let (fill, own, align, merged_up) =
                    match cell.as_ref().and_then(|c| c.1.table.as_ref()) {
                        Some(TablePart::Cell {
                            fill,
                            borders,
                            align,
                            merged_up,
                            ..
                        }) => (*fill, *borders, *align, *merged_up),
                        _ => (None, Borders::default(), 0, false),
                    };
                if let Some(color) = fill {
                    block
                        .rects
                        .push(rect(px(x), px(0.), px(width), height, color));
                }

                // 표 설정, 첫 행 설정, 칸 설정 순서로 덮어쓴다.
                let first = row_index == 0;
                let pick = |layers: [Edge; 3]| layers.into_iter().rev().find_map(|e| e).flatten();
                let conditional = |edge: Edge| if first { edge } else { None };
                let top = pick([
                    if first { borders.top } else { borders.inside_h },
                    conditional(first_row.top),
                    own.top,
                ])
                .filter(|_| !merged_up);
                let last = row_index + 1 == row_count;
                let bottom = pick([
                    if last {
                        borders.bottom
                    } else {
                        borders.inside_h
                    },
                    conditional(first_row.bottom),
                    own.bottom,
                ])
                .filter(|_| last || first);
                let left = pick([
                    if column == 0 {
                        borders.left
                    } else {
                        borders.inside_v
                    },
                    conditional(first_row.left),
                    own.left,
                ]);
                let right = pick([
                    if column + span >= count {
                        borders.right
                    } else {
                        borders.inside_v
                    },
                    conditional(first_row.right),
                    own.right,
                ])
                .filter(|_| column + span >= count);
                let thin = px(1.);
                for (color, rx, ry, rw, rh) in [
                    (top, px(x), px(0.), px(width), thin),
                    (bottom, px(x), height - thin, px(width), thin),
                    (left, px(x), px(0.), thin, height),
                    (right, px(x + width) - thin, px(0.), thin, height),
                ] {
                    if let Some(color) = color {
                        lines.push(rect(rx, ry, rw, rh, color));
                    }
                }

                let slack = (height - px(2.) - content.height).max(px(0.));
                let shift = px(1.)
                    + match align {
                        1 => slack / 2.,
                        2 => slack,
                        _ => px(0.),
                    };
                for line in &mut content.rows {
                    // 칸 안쪽 표의 줄은 이미 자기 칸을 갖고 있다.
                    if line.cell.is_none() {
                        line.cell = Some((key, row_index, column));
                        line.left = px(-*margin_left);
                        line.right = px(width - *margin_left);
                    }
                }
                let offset = point(px(x + margin_left), shift);
                block.append(content, offset.x, offset.y);
            }
            // 테두리는 배경 위에 그린다.
            block.rects.extend(lines);
            block.height = height;
            result.push(block);
        }
        result
    }
}
