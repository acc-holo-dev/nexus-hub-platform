//! Общие типы для серверных списков. Фильтры доступа задаёт владелец запроса.
pub mod money;

use serde::Deserialize;
use uuid::Uuid;

const PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, Deserialize)]
#[serde(try_from = "String")]
pub struct Cursor {
    micros: i64,
    id: Uuid,
}

impl TryFrom<String> for Cursor {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let invalid = "Некорректная ссылка на страницу";
        let (at, id) = value.split_once('.').ok_or(invalid)?;
        let micros = at.parse().map_err(|_| invalid)?;
        // В этом диапазоне множитель интервала PostgreSQL точно представляет микросекунды.
        if !(0..(1_i64 << 53)).contains(&micros) {
            return Err(invalid);
        }
        Ok(Self {
            micros,
            id: id.parse().map_err(|_| invalid)?,
        })
    }
}

#[derive(Default, Deserialize)]
pub struct Pagination {
    after: Option<Cursor>,
}

impl Pagination {
    pub fn from_cursor(after: Option<Cursor>) -> Self {
        Self { after }
    }
    pub fn bounds(self) -> (Option<i64>, Option<Uuid>, i64) {
        (
            self.after.map(|c| c.micros),
            self.after.map(|c| c.id),
            PAGE_SIZE as i64 + 1,
        )
    }
}

pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

impl<T> Page<T> {
    /// Курсор указывает на последнюю показанную строку. Лишняя строка доказывает наличие продолжения.
    pub fn from_rows<R>(rows: Vec<R>, convert: impl Fn(R) -> (T, i64, Uuid)) -> Self {
        let more = rows.len() > PAGE_SIZE;
        let mut next = None;
        let items = rows
            .into_iter()
            .take(PAGE_SIZE)
            .enumerate()
            .map(|(i, row)| {
                let (item, at, id) = convert(row);
                if more && i + 1 == PAGE_SIZE {
                    next = Some(format!("{at}.{id}"));
                }
                item
            })
            .collect();
        Self { items, next }
    }
}
