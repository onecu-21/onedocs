//! 목록 번호 매기기.

use std::collections::HashMap;

use crate::docx::styles::{ListLevel, Numbering};

fn format_number(value: u32, format: &str) -> String {
    let letter = |base: u8| {
        let index = (value.max(1) - 1) % 26;
        char::from(base + index as u8).to_string()
    };
    let cycle = |set: &str| {
        let index = (value.max(1) - 1) as usize % set.chars().count();
        set.chars().nth(index).into_iter().collect()
    };
    match format {
        "lowerLetter" => letter(b'a'),
        "upperLetter" => letter(b'A'),
        "lowerRoman" => roman(value).to_lowercase(),
        "upperRoman" => roman(value),
        "ganada" => cycle("가나다라마바사아자차카타파하"),
        "chosung" => cycle("ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅊㅋㅌㅍㅎ"),
        _ => value.to_string(),
    }
}

fn roman(mut value: u32) -> String {
    if value >= 4000 {
        return value.to_string();
    }
    let mut result = String::new();
    for (amount, symbol) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while value >= amount {
            result.push_str(symbol);
            value -= amount;
        }
    }
    result
}

#[derive(Default)]
pub struct Counters(HashMap<u32, [Option<u32>; 9]>);

impl Counters {
    /// 다음 번호를 매기고 표시할 문자열을 만든다.
    pub fn label(
        &mut self,
        numbering: &Numbering,
        id: u32,
        level: u8,
    ) -> Option<(String, ListLevel)> {
        let level = level.min(8);
        let settings = numbering.levels.get(&(id, level))?;
        let values = self.0.entry(id).or_default();
        let index = usize::from(level);
        values[index] = Some(values[index].map_or(settings.start, |v| v.saturating_add(1)));
        values[index + 1..].fill(None);

        let label = if settings.format == "bullet" {
            ["•", "◦", "▪"][index % 3].to_string()
        } else {
            let mut label = settings.text.clone();
            for upper in 0..=level {
                let Some(other) = numbering.levels.get(&(id, upper)) else {
                    continue;
                };
                let value = values[usize::from(upper)].unwrap_or(other.start);
                label = label.replace(
                    &format!("%{}", upper + 1),
                    &format_number(value, &other.format),
                );
            }
            label
        };
        Some((label, settings.clone()))
    }
}
