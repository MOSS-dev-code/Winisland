// Modified by MOSS-dev-code, 2026-12;
use super::locale;
use crate::json::{self, Json};

pub(crate) const MAX_TODOS: usize = 300;
const MAX_TITLE_CHARS: usize = 180;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LocalTime {
    pub(crate) year: u16,
    pub(crate) month: u16,
    pub(crate) day: u16,
    pub(crate) hour: u16,
    pub(crate) minute: u16,
}

impl LocalTime {
    pub(crate) fn add_minutes(self, minutes: i64) -> Option<Self> {
        let total = days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        )
        .checked_mul(1440)?
        .checked_add(i64::from(self.hour) * 60 + i64::from(self.minute))?
        .checked_add(minutes)?;
        let day = total.div_euclid(1440);
        let minute = total.rem_euclid(1440);
        let (year, month, date) = civil_from_days(day);
        let year = u16::try_from(year).ok().filter(|year| *year <= 9999)?;
        Some(Self {
            year,
            month: u16::try_from(month).ok()?,
            day: u16::try_from(date).ok()?,
            hour: u16::try_from(minute / 60).ok()?,
            minute: u16::try_from(minute % 60).ok()?,
        })
    }

    pub(crate) fn full(self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }

    pub(crate) fn display(self, now: Self, language: &str) -> String {
        let text = locale::text(language);
        let days = days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        ) - days_from_civil(
            i64::from(now.year),
            i64::from(now.month),
            i64::from(now.day),
        );
        let clock = format!("{:02}:{:02}", self.hour, self.minute);
        if days == 0 {
            format!("{} {clock}", text.today)
        } else if days == 1 {
            format!("{} {clock}", text.tomorrow)
        } else if self.year == now.year {
            format!("{:02}-{:02} {clock}", self.month, self.day)
        } else {
            self.full()
        }
    }
}

pub(crate) fn days_in_month(year: u16, month: u16) -> u16 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn is_leap(year: u16) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TodoItem {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) reminder: Option<LocalTime>,
    pub(crate) notified: bool,
    pub(crate) completed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Saved {
    pub(crate) todos: Vec<TodoItem>,
    pub(crate) next_id: u64,
    pub(crate) reminder_enabled: bool,
    pub(crate) default_reminder_minutes: u32,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            todos: Vec::new(),
            next_id: 1,
            reminder_enabled: true,
            default_reminder_minutes: 0,
        }
    }
}

impl Saved {
    pub(crate) fn find(&self, id: u64) -> Option<&TodoItem> {
        self.todos.iter().find(|todo| todo.id == id)
    }

    pub(crate) fn position(&self, id: u64) -> Option<usize> {
        self.todos.iter().position(|todo| todo.id == id)
    }

    pub(crate) fn add(&mut self, title: &str, reminder: Option<LocalTime>) -> Result<u64, String> {
        let title = clean_title(title)?;
        if self.todos.len() >= MAX_TODOS {
            return Err("The to-do list is full (300 tasks)".into());
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.todos.push(TodoItem {
            id,
            title,
            reminder,
            notified: false,
            completed: false,
        });
        Ok(id)
    }

    pub(crate) fn update(
        &mut self,
        id: u64,
        title: Option<&str>,
        reminder: Option<Option<LocalTime>>,
    ) -> Result<(), String> {
        let index = self.position(id).ok_or("No to-do has that id")?;
        let todo = &mut self.todos[index];
        if let Some(title) = title {
            todo.title = clean_title(title)?;
        }
        if let Some(reminder) = reminder {
            todo.reminder = reminder;
            todo.notified = false;
        }
        Ok(())
    }

    pub(crate) fn set_completed(&mut self, id: u64, completed: bool) -> Result<(), String> {
        let index = self.position(id).ok_or("No to-do has that id")?;
        self.todos[index].completed = completed;
        Ok(())
    }

    pub(crate) fn remove(&mut self, id: u64) -> Result<(), String> {
        let index = self.position(id).ok_or("No to-do has that id")?;
        self.todos.remove(index);
        Ok(())
    }

    pub(crate) fn clear_completed(&mut self) -> usize {
        let before = self.todos.len();
        self.todos.retain(|todo| !todo.completed);
        before - self.todos.len()
    }

    pub(crate) fn ordered(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.todos.len()).collect();
        indices.sort_by(|left, right| {
            let a = &self.todos[*left];
            let b = &self.todos[*right];
            a.completed
                .cmp(&b.completed)
                .then_with(|| match (a.reminder, b.reminder) {
                    (Some(a), Some(b)) => a.cmp(&b),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
                .then_with(|| a.id.cmp(&b.id))
        });
        indices
    }

    pub(crate) fn counts(&self) -> (usize, usize) {
        self.todos.iter().fold((0, 0), |(open, done), todo| {
            if todo.completed {
                (open, done + 1)
            } else {
                (open + 1, done)
            }
        })
    }

    pub(crate) fn due(&self, now: LocalTime) -> Vec<&TodoItem> {
        if !self.reminder_enabled {
            return Vec::new();
        }
        let mut due: Vec<_> = self
            .todos
            .iter()
            .filter(|todo| {
                !todo.completed
                    && !todo.notified
                    && todo.reminder.is_some_and(|reminder| reminder <= now)
            })
            .collect();
        due.sort_by_key(|todo| (todo.reminder, todo.id));
        due
    }

    pub(crate) fn mark_notified(&mut self, ids: &[u64]) {
        for todo in &mut self.todos {
            if ids.contains(&todo.id) {
                todo.notified = true;
            }
        }
    }

    pub(crate) fn encode(&self) -> String {
        let todos: Vec<String> = self
            .todos
            .iter()
            .map(|todo| {
                let reminder = todo
                    .reminder
                    .map(|value| json::string(&value.full()))
                    .unwrap_or_else(|| "null".into());
                format!(
                    "{{\"id\":{},\"title\":{},\"reminder\":{},\"notified\":{},\"completed\":{}}}",
                    todo.id,
                    json::string(&todo.title),
                    reminder,
                    todo.notified,
                    todo.completed
                )
            })
            .collect();
        format!(
            "{{\"next_id\":{},\"reminder_enabled\":{},\"default_reminder_minutes\":{},\"todos\":[{}]}}",
            self.next_id,
            self.reminder_enabled,
            self.default_reminder_minutes,
            todos.join(",")
        )
    }

    pub(crate) fn decode(text: &str) -> Result<Self, String> {
        let root = json::parse(text)?;
        if !matches!(root, Json::Object(_)) {
            return Err("Saved to-dos are not an object".into());
        }
        let mut saved = Self::default();
        if let Some(enabled) = root.get("reminder_enabled").and_then(Json::as_bool) {
            saved.reminder_enabled = enabled;
        }
        if let Some(minutes) = root.get("default_reminder_minutes").and_then(Json::as_u64) {
            saved.default_reminder_minutes = u32::try_from(minutes.min(1440)).unwrap_or(0);
        }
        let mut highest = 0;
        if let Some(todos) = root.get("todos").and_then(Json::as_array) {
            for value in todos.iter().take(MAX_TODOS) {
                let Some(id) = value.get("id").and_then(Json::as_u64).filter(|id| *id > 0) else {
                    continue;
                };
                let Some(title) = value.get("title").and_then(Json::as_str) else {
                    continue;
                };
                let Ok(title) = clean_title(title) else {
                    continue;
                };
                let reminder = value
                    .get("reminder")
                    .and_then(Json::as_str)
                    .and_then(|raw| parse_reminder(raw, LocalTime::default()).unwrap_or_default());
                if saved.todos.iter().any(|todo| todo.id == id) {
                    continue;
                }
                saved.todos.push(TodoItem {
                    id,
                    title,
                    reminder,
                    notified: value
                        .get("notified")
                        .and_then(Json::as_bool)
                        .unwrap_or(false),
                    completed: value
                        .get("completed")
                        .and_then(Json::as_bool)
                        .unwrap_or(false),
                });
                highest = highest.max(id);
            }
        }
        let next = root.get("next_id").and_then(Json::as_u64).unwrap_or(1);
        saved.next_id = next.max(highest.saturating_add(1)).max(1);
        Ok(saved)
    }
}

fn clean_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("Enter what you need to do".into());
    }
    let mut out: String = title.chars().take(MAX_TITLE_CHARS).collect();
    if out.chars().count() > MAX_TITLE_CHARS {
        out = out.chars().take(MAX_TITLE_CHARS).collect();
    }
    Ok(out)
}

pub(crate) fn parse_reminder(input: &str, now: LocalTime) -> Result<Option<LocalTime>, ()> {
    let raw = input.trim().replace('：', ":");
    if raw.is_empty() {
        return Ok(None);
    }
    let lowered = raw.to_ascii_lowercase();
    if let Some(minutes) = relative_minutes(&lowered) {
        return if minutes > 0 {
            now.add_minutes(minutes).map(Some).ok_or(())
        } else {
            Err(())
        };
    }
    let named = [
        ("明天", 1_u16, None),
        ("明早", 1, Some((9, 0))),
        ("tomorrow", 1, None),
        ("今天", 0, None),
        ("今晚", 0, Some((20, 0))),
        ("today", 0, None),
        ("tonight", 0, Some((20, 0))),
    ];
    for (prefix, offset, default_clock) in named {
        if let Some(rest) = lowered.strip_prefix(prefix) {
            let rest = rest.trim().trim_start_matches([',', '，']).trim();
            let (hour, minute) = if rest.is_empty() {
                default_clock.ok_or(())?
            } else {
                parse_clock(rest).ok_or(())?
            };
            let date = now.add_minutes(i64::from(offset) * 1440).ok_or(())?;
            return Ok(Some(LocalTime {
                year: date.year,
                month: date.month,
                day: date.day,
                hour,
                minute,
            }));
        }
    }
    let normalized = raw
        .replace(['年', '月'], "-")
        .replace(['日', '号'], " ")
        .replace('T', " ");
    let mut parts = normalized.split_whitespace();
    let first = parts.next().ok_or(())?;
    let second = parts.next();
    if parts.next().is_some() {
        return Err(());
    }
    if let Some(clock) = second {
        let (year, month, day) = parse_date(first, now.year).ok_or(())?;
        let (hour, minute) = parse_clock(clock).ok_or(())?;
        return Ok(Some(LocalTime {
            year,
            month,
            day,
            hour,
            minute,
        }));
    }
    if first.contains(['-', '/', '.']) {
        let (year, month, day) = parse_date(first, now.year).ok_or(())?;
        return Ok(Some(LocalTime {
            year,
            month,
            day,
            hour: 9,
            minute: 0,
        }));
    }
    let (hour, minute) = parse_clock(first).ok_or(())?;
    let mut value = LocalTime {
        year: now.year,
        month: now.month,
        day: now.day,
        hour,
        minute,
    };
    if value <= now {
        value = value.add_minutes(1440).ok_or(())?;
    }
    Ok(Some(value))
}

fn relative_minutes(lowered: &str) -> Option<i64> {
    let compact = lowered.trim_start_matches('+').trim();
    let table = [
        ("minutes", 1.0),
        ("minute", 1.0),
        ("mins", 1.0),
        ("min", 1.0),
        ("分钟", 1.0),
        ("hours", 60.0),
        ("hour", 60.0),
        ("hrs", 60.0),
        ("hr", 60.0),
        ("小时", 60.0),
        ("days", 1440.0),
        ("day", 1440.0),
        ("天", 1440.0),
        ("m", 1.0),
        ("h", 60.0),
        ("d", 1440.0),
    ];
    for (suffix, factor) in table {
        if let Some(number) = compact.strip_suffix(suffix)
            && !number.trim().is_empty()
        {
            let value = number.trim().parse::<f64>().ok()?;
            if !value.is_finite() || value < 0.0 {
                return None;
            }
            let minutes = (value * factor).round();
            if minutes > 10.0 * 366.0 * 1440.0 {
                return None;
            }
            return Some(minutes as i64);
        }
    }
    if compact.chars().all(|character| character.is_ascii_digit()) {
        let value = compact.parse::<i64>().ok()?;
        return (value <= 10 * 366 * 1440).then_some(value);
    }
    None
}

fn parse_clock(value: &str) -> Option<(u16, u16)> {
    let mut parts = value.trim().split(':');
    let hour = parts.next()?.trim().parse::<u16>().ok()?;
    let minute = parts.next()?.trim().parse::<u16>().ok()?;
    if let Some(seconds) = parts.next() {
        seconds.trim().parse::<u16>().ok()?;
    }
    if parts.next().is_some() || hour > 23 || minute > 59 {
        return None;
    }
    Some((hour, minute))
}

fn parse_date(value: &str, current_year: u16) -> Option<(u16, u16, u16)> {
    let parts: Vec<_> = value
        .split(['-', '/', '.'])
        .filter(|part| !part.trim().is_empty())
        .collect();
    let (year, month, day) = match parts.as_slice() {
        [year, month, day] => (
            year.trim().parse::<u16>().ok()?,
            month.trim().parse::<u16>().ok()?,
            day.trim().parse::<u16>().ok()?,
        ),
        [month, day] => (
            current_year,
            month.trim().parse::<u16>().ok()?,
            day.trim().parse::<u16>().ok()?,
        ),
        _ => return None,
    };
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
    {
        return None;
    }
    Some((year, month, day))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Title,
    Reminder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Quick {
    Plus10,
    Plus60,
    Tomorrow,
    Clear,
}

impl Quick {
    pub(crate) const ALL: [Self; 4] = [Self::Plus10, Self::Plus60, Self::Tomorrow, Self::Clear];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    New,
    Row(u64),
    Toggle(u64),
    List,
    Field(Field),
    Quick(Quick),
    Save,
    Cancel,
    Delete,
}

#[derive(Clone, Debug)]
pub(crate) struct Editor {
    pub(crate) id: Option<u64>,
    pub(crate) title: String,
    pub(crate) reminder: String,
    pub(crate) error: Option<String>,
}

pub(crate) struct State {
    pub(crate) saved: Saved,
    pub(crate) editing: Option<Editor>,
    pub(crate) active_field: Option<Field>,
    pub(crate) scroll: usize,
    pub(crate) language: String,
    pub(crate) regions: Vec<Action>,
}

impl State {
    pub(crate) fn new(language: String) -> Self {
        Self {
            saved: Saved::default(),
            editing: None,
            active_field: None,
            scroll: 0,
            language,
            regions: Vec::new(),
        }
    }

    pub(crate) fn text(&self) -> &'static locale::Text {
        locale::text(&self.language)
    }

    pub(crate) fn open_new(&mut self) {
        self.editing = Some(Editor {
            id: None,
            title: String::new(),
            reminder: String::new(),
            error: None,
        });
        self.active_field = None;
        self.scroll = 0;
    }

    pub(crate) fn open_edit(&mut self, id: u64) {
        let Some(todo) = self.saved.find(id).cloned() else {
            return;
        };
        self.editing = Some(Editor {
            id: Some(id),
            title: todo.title,
            reminder: todo.reminder.map(LocalTime::full).unwrap_or_default(),
            error: None,
        });
        self.active_field = None;
        self.scroll = 0;
    }

    pub(crate) fn close_editor(&mut self) {
        self.editing = None;
        self.active_field = None;
        self.scroll = 0;
    }
}
