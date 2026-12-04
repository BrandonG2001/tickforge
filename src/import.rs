//! Import from Microsoft To Do, using the JSON that the Microsoft Graph API returns.
//!
//! Two shapes are accepted, each either as a bare array or wrapped in Graph's
//! `{"value": [...]}` page:
//!
//! * lists with their tasks nested under `"tasks"`, as written by
//!   `scripts/export-ms-todo.ps1`;
//! * plain tasks, as returned by `GET /me/todo/lists/{id}/tasks`; they go into one new list.
//!
//! The whole file is parsed before anything is added, so a bad file changes nothing.

use std::num::NonZeroU16;

use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use serde::Deserialize;
use thiserror::Error;

use crate::model::{ListId, Recurrence, Reminder, Step, TodoData};

/// Errors importing a Microsoft To Do export.
#[derive(Debug, Error)]
pub enum ImportError {
    /// The file is not JSON in one of the accepted shapes.
    #[error("this is not a Microsoft To Do export: {0}")]
    Format(#[from] serde_json::Error),
}

/// What an import added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportSummary {
    /// Lists created.
    pub lists: usize,
    /// Tasks added.
    pub tasks: usize,
    /// Tasks whose repeat pattern Tickforge cannot express; they were imported without it.
    pub repeats_dropped: usize,
    /// The first list tasks went into, to show after importing.
    pub first_list: Option<ListId>,
}

/// Settings that apply to the whole import.
#[derive(Debug, Clone)]
pub struct ImportContext<'a> {
    /// Name of the list for plain tasks that come without one (usually the file name).
    pub fallback_list_name: &'a str,
    /// Current time; reminders before it count as already shown, so an import never
    /// floods the desktop with old notifications.
    pub now: &'a Zoned,
}

/// A Graph page (`{"value": [...]}`) or a bare array.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum GraphFile {
    Page { value: Vec<GraphEntry> },
    Entries(Vec<GraphEntry>),
}

/// One entry: a list (has `displayName`) or a task (has `title`).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum GraphEntry {
    List(GraphList),
    Task(Box<GraphTask>),
}

/// Graph `todoTaskList`, with its tasks nested by the export script.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphList {
    display_name: String,
    #[serde(default)]
    wellknown_list_name: Option<String>,
    #[serde(default)]
    tasks: Vec<GraphTask>,
}

/// Graph `todoTask`; fields Tickforge has no place for are ignored.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphTask {
    title: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    importance: Option<String>,
    #[serde(default)]
    body: Option<GraphBody>,
    #[serde(default)]
    due_date_time: Option<GraphDateTime>,
    #[serde(default)]
    is_reminder_on: bool,
    #[serde(default)]
    reminder_date_time: Option<GraphDateTime>,
    #[serde(default)]
    completed_date_time: Option<GraphDateTime>,
    #[serde(default)]
    created_date_time: Option<String>,
    #[serde(default)]
    recurrence: Option<GraphRecurrence>,
    #[serde(default)]
    checklist_items: Vec<GraphChecklistItem>,
}

/// Graph `itemBody`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphBody {
    #[serde(default)]
    content: String,
    #[serde(default)]
    content_type: Option<String>,
}

/// Graph `dateTimeTimeZone`: a wall-clock time plus the zone it is in.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphDateTime {
    date_time: String,
    #[serde(default)]
    time_zone: Option<String>,
}

/// Graph `patternedRecurrence` (only the pattern matters here).
#[derive(Debug, Deserialize)]
struct GraphRecurrence {
    pattern: GraphPattern,
}

/// Graph `recurrencePattern`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphPattern {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default = "one")]
    interval: u16,
    #[serde(default)]
    days_of_week: Vec<String>,
}

/// Graph `checklistItem` (a step).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphChecklistItem {
    display_name: String,
    #[serde(default)]
    is_checked: bool,
}

/// Serde default for a missing interval.
fn one() -> u16 {
    1
}

/// Add the lists and tasks from a Microsoft To Do export to `data`.
///
/// To Do's default "Tasks" list goes into Tickforge's own Tasks list; every other list is
/// created new. The "Flagged email" list is skipped, since its items are emails.
///
/// # Arguments
///
/// * `data` - Where to add the imported lists and tasks
/// * `json` - Contents of the export file
/// * `context` - Fallback list name and the current time
///
/// # Returns
///
/// Counts of what was added
///
/// # Errors
///
/// Returns [`ImportError::Format`] if `json` is not an accepted shape; nothing is added then.
///
/// # Examples
///
/// ```
/// use jiff::Zoned;
/// use tickforge::import::{ImportContext, import_ms_todo};
/// use tickforge::model::TodoData;
///
/// let json = br#"{"value": [{"title": "Buy milk", "importance": "high"}]}"#;
/// let mut data = TodoData::default();
/// let now = Zoned::now();
/// let context = ImportContext { fallback_list_name: "Groceries", now: &now };
///
/// let summary = import_ms_todo(&mut data, json, &context)?;
///
/// assert_eq!(summary.tasks, 1);
/// assert!(data.tasks()[0].important);
/// # Ok::<(), tickforge::import::ImportError>(())
/// ```
pub fn import_ms_todo(
    data: &mut TodoData,
    json: &[u8],
    context: &ImportContext<'_>,
) -> Result<ImportSummary, ImportError> {
    let entries = match serde_json::from_slice(json)? {
        GraphFile::Page { value } | GraphFile::Entries(value) => value,
    };
    let mut summary = ImportSummary::default();
    let mut loose_tasks = Vec::new();
    for entry in entries {
        match entry {
            GraphEntry::List(list) => import_list(data, list, context, &mut summary),
            GraphEntry::Task(task) => loose_tasks.push(*task),
        }
    }
    if !loose_tasks.is_empty() {
        let list = GraphList {
            display_name: context.fallback_list_name.to_owned(),
            wellknown_list_name: None,
            tasks: loose_tasks,
        };
        import_list(data, list, context, &mut summary);
    }
    Ok(summary)
}

/// Import one list and its tasks.
fn import_list(
    data: &mut TodoData,
    list: GraphList,
    context: &ImportContext<'_>,
    summary: &mut ImportSummary,
) {
    let list_id = match list.wellknown_list_name.as_deref() {
        Some("flaggedEmails") => return,
        Some("defaultList") => data.inbox(),
        _ => {
            summary.lists += 1;
            data.add_list(&list.display_name)
        }
    };
    summary.first_list.get_or_insert(list_id);
    for task in list.tasks {
        import_task(data, list_id, task, context, summary);
    }
}

/// Import one task into `list_id`.
fn import_task(
    data: &mut TodoData,
    list_id: ListId,
    graph: GraphTask,
    context: &ImportContext<'_>,
    summary: &mut ImportSummary,
) {
    let local = context.now.time_zone();
    let created = graph
        .created_date_time
        .as_deref()
        .and_then(|text| text.parse::<Timestamp>().ok())
        .unwrap_or_else(|| context.now.timestamp());
    let recurrence = graph
        .recurrence
        .as_ref()
        .map(|graph| to_recurrence(&graph.pattern));
    summary.repeats_dropped += usize::from(matches!(recurrence, Some(None)));
    let reminder = graph
        .reminder_date_time
        .as_ref()
        .filter(|_| graph.is_reminder_on)
        .and_then(|at| to_local(at, local))
        .map(|at| Reminder {
            at,
            notified: at <= context.now.datetime(),
        });
    let completed = graph
        .completed_date_time
        .as_ref()
        .and_then(|at| to_zoned(at, local))
        .map_or(created, |at| at.timestamp());

    // `add_task` only fails for a missing list, and `list_id` was just found or made.
    let Ok(task) = data.add_task(list_id, &graph.title, created) else {
        return;
    };
    task.important = graph.importance.as_deref() == Some("high");
    // A due date is a whole day: take Graph's date as written, without converting zones,
    // which could move it to the day before.
    task.due = graph
        .due_date_time
        .as_ref()
        .and_then(|due| parse_date_time(&due.date_time))
        .map(DateTime::date);
    task.recurrence = recurrence.flatten();
    task.reminder = reminder;
    task.notes = graph.body.map(body_text).unwrap_or_default();
    task.steps = graph
        .checklist_items
        .into_iter()
        .map(|item| Step {
            title: item.display_name,
            done: item.is_checked,
        })
        .collect();
    if graph.status.as_deref() == Some("completed") {
        task.set_done(true, completed);
    }
    summary.tasks += 1;
}

/// Map a Graph repeat pattern onto Tickforge's.
///
/// # Returns
///
/// `None` for patterns with no equivalent (such as "the second Tuesday of every month")
fn to_recurrence(pattern: &GraphPattern) -> Option<Recurrence> {
    const WEEKDAYS: [&str; 5] = ["monday", "tuesday", "wednesday", "thursday", "friday"];
    let every_days = |days: u16| NonZeroU16::new(days).map(Recurrence::EveryDays);
    let is_workweek = pattern.days_of_week.len() == WEEKDAYS.len()
        && WEEKDAYS
            .iter()
            .all(|day| pattern.days_of_week.iter().any(|given| given == day));
    match (pattern.kind.as_str(), pattern.interval) {
        ("daily", 1) => Some(Recurrence::Daily),
        ("daily", days) => every_days(days),
        ("weekly", 1) if is_workweek => Some(Recurrence::Weekdays),
        // Several days a week (other than Monday to Friday) has no equivalent.
        ("weekly", _) if pattern.days_of_week.len() > 1 => None,
        ("weekly", 1) => Some(Recurrence::Weekly),
        ("weekly", weeks) => weeks.checked_mul(7).and_then(every_days),
        ("absoluteMonthly", 1) => Some(Recurrence::Monthly),
        ("absoluteYearly", 1) => Some(Recurrence::Yearly),
        _ => None,
    }
}

/// Graph writes up to seven fractional digits ("2026-01-05T00:00:00.0000000").
fn parse_date_time(text: &str) -> Option<DateTime> {
    text.parse().ok()
}

/// A Graph date-time as an instant, in its own time zone.
///
/// Zones jiff does not know (Windows names such as "Pacific Standard Time") are taken as
/// local time, which is right for anyone importing their own tasks on their own computer.
fn to_zoned(value: &GraphDateTime, local: &TimeZone) -> Option<Zoned> {
    let wall_clock = parse_date_time(&value.date_time)?;
    let zone = value
        .time_zone
        .as_deref()
        .and_then(|name| TimeZone::get(name).ok())
        .unwrap_or_else(|| local.clone());
    wall_clock.to_zoned(zone).ok()
}

/// A Graph date-time as local wall-clock time.
fn to_local(value: &GraphDateTime, local: &TimeZone) -> Option<DateTime> {
    Some(
        to_zoned(value, local)?
            .with_time_zone(local.clone())
            .datetime(),
    )
}

/// Note text from a Graph body, with HTML tags removed.
fn body_text(body: GraphBody) -> String {
    if body.content_type.as_deref() != Some("html") {
        return body.content.trim().to_owned();
    }
    let mut text = String::with_capacity(body.content.len());
    let mut in_tag = false;
    for character in body.content.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(character),
            _ => {}
        }
    }
    // `&amp;` goes last so "&amp;lt;" becomes "&lt;", not "<".
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    /// "Now" for tests: 10 Jan 2026, 12:00 in UTC.
    fn now() -> Zoned {
        date(2026, 1, 10)
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .expect("valid time")
    }

    fn import(data: &mut TodoData, json: &str) -> Result<ImportSummary, ImportError> {
        let now = now();
        let context = ImportContext {
            fallback_list_name: "Imported",
            now: &now,
        };
        import_ms_todo(data, json.as_bytes(), &context)
    }

    const EXPORT: &str = r#"{
      "value": [
        {
          "displayName": "Tasks",
          "wellknownListName": "defaultList",
          "tasks": [
            {
              "title": "Pay rent",
              "status": "notStarted",
              "importance": "high",
              "createdDateTime": "2026-01-01T08:00:00.1234567Z",
              "dueDateTime": {"dateTime": "2026-02-01T00:00:00.0000000", "timeZone": "UTC"},
              "isReminderOn": true,
              "reminderDateTime": {"dateTime": "2026-01-31T09:00:00.0000000", "timeZone": "UTC"},
              "recurrence": {"pattern": {"type": "absoluteMonthly", "interval": 1}},
              "body": {"content": "<p>Transfer &amp; check</p>", "contentType": "html"},
              "checklistItems": [
                {"displayName": "Log in", "isChecked": true},
                {"displayName": "Send", "isChecked": false}
              ]
            }
          ]
        },
        {"displayName": "Flagged email", "wellknownListName": "flaggedEmails",
         "tasks": [{"title": "Re: invoice"}]},
        {
          "displayName": "Garden",
          "wellknownListName": "none",
          "tasks": [
            {
              "title": "Mow",
              "status": "completed",
              "completedDateTime": {"dateTime": "2026-01-02T10:00:00.0000000", "timeZone": "UTC"},
              "isReminderOn": true,
              "reminderDateTime": {"dateTime": "2026-01-01T09:00:00.0000000", "timeZone": "UTC"},
              "recurrence": {"pattern": {"type": "relativeMonthly", "interval": 1}}
            }
          ]
        }
      ]
    }"#;

    #[test]
    fn imports_lists_tasks_and_their_details() {
        let mut data = TodoData::default();

        let summary = import(&mut data, EXPORT).expect("valid export");

        assert_eq!(
            summary.lists, 1,
            "Tasks goes into the inbox, flagged email is skipped"
        );
        assert_eq!(summary.tasks, 2);
        assert_eq!(summary.repeats_dropped, 1);
        assert_eq!(summary.first_list, Some(data.inbox()));
        let rent = &data.tasks()[0];
        assert_eq!(rent.list_id(), data.inbox());
        assert!(rent.important && !rent.is_done());
        assert_eq!(rent.due, Some(date(2026, 2, 1)));
        assert_eq!(rent.recurrence, Some(Recurrence::Monthly));
        assert_eq!(rent.notes, "Transfer & check");
        assert_eq!(rent.steps.len(), 2);
        assert!(rent.steps[0].done && !rent.steps[1].done);
        assert_eq!(
            rent.created_at(),
            "2026-01-01T08:00:00.1234567Z".parse().expect("timestamp")
        );
        let reminder = rent.reminder.expect("reminder kept");
        assert!(!reminder.notified, "a future reminder still goes off");
        let mow = &data.tasks()[1];
        assert_eq!(data.list_name(mow.list_id()), Some("Garden"));
        assert!(mow.is_done());
        assert_eq!(mow.recurrence, None);
        assert!(mow.reminder.is_some_and(|reminder| reminder.notified));
    }

    #[test]
    fn plain_task_page_goes_into_one_new_list() {
        let mut data = TodoData::default();
        let json = r#"{"value": [{"title": "a"}, {"title": "b"}], "@odata.context": "x"}"#;

        let summary = import(&mut data, json).expect("valid page");

        let list = summary.first_list.expect("list made");
        assert_eq!(data.list_name(list), Some("Imported"));
        assert_eq!(summary.tasks, 2);
    }

    #[test]
    fn bare_array_of_lists_is_accepted() {
        let mut data = TodoData::default();

        let summary = import(&mut data, r#"[{"displayName": "Work"}]"#).expect("valid");

        assert_eq!(summary.lists, 1);
        assert_eq!(summary.tasks, 0);
    }

    #[test]
    fn bad_file_changes_nothing() {
        let mut data = TodoData::default();
        let before = data.clone();

        let result = import(&mut data, r#"{"lists": "not graph"}"#);

        assert!(matches!(result, Err(ImportError::Format(_))));
        assert_eq!(data, before);
    }

    #[test]
    fn repeat_patterns_map_where_possible() {
        let pattern = |kind: &str, interval: u16, days: &[&str]| GraphPattern {
            kind: kind.to_owned(),
            interval,
            days_of_week: days.iter().map(|day| (*day).to_owned()).collect(),
        };
        let workweek = ["monday", "tuesday", "wednesday", "thursday", "friday"];
        let days = |count| NonZeroU16::new(count).map(Recurrence::EveryDays);

        assert_eq!(
            to_recurrence(&pattern("daily", 1, &[])),
            Some(Recurrence::Daily)
        );
        assert_eq!(to_recurrence(&pattern("daily", 3, &[])), days(3));
        assert_eq!(
            to_recurrence(&pattern("weekly", 1, &workweek)),
            Some(Recurrence::Weekdays)
        );
        assert_eq!(
            to_recurrence(&pattern("weekly", 1, &["monday"])),
            Some(Recurrence::Weekly)
        );
        assert_eq!(to_recurrence(&pattern("weekly", 2, &["monday"])), days(14));
        assert_eq!(
            to_recurrence(&pattern("weekly", 1, &["monday", "friday"])),
            None
        );
        assert_eq!(to_recurrence(&pattern("absoluteMonthly", 2, &[])), None);
        assert_eq!(
            to_recurrence(&pattern("absoluteYearly", 1, &[])),
            Some(Recurrence::Yearly)
        );
    }

    #[test]
    fn unknown_zone_is_taken_as_local_and_due_dates_keep_their_day() {
        let local = TimeZone::fixed(jiff::tz::offset(-8));
        let value = GraphDateTime {
            date_time: "2026-03-01T00:00:00.0000000".to_owned(),
            time_zone: Some("Pacific Standard Time".to_owned()),
        };

        assert_eq!(
            to_local(&value, &local),
            Some(date(2026, 3, 1).at(0, 0, 0, 0))
        );
        assert_eq!(
            parse_date_time(&value.date_time).map(DateTime::date),
            Some(date(2026, 3, 1))
        );
    }

    #[test]
    fn utc_reminder_is_converted_to_local_time() {
        let local = TimeZone::fixed(jiff::tz::offset(2));
        let value = GraphDateTime {
            date_time: "2026-03-01T09:00:00".to_owned(),
            time_zone: Some("UTC".to_owned()),
        };

        assert_eq!(
            to_local(&value, &local),
            Some(date(2026, 3, 1).at(11, 0, 0, 0))
        );
    }

    #[test]
    fn plain_text_body_is_kept_as_is() {
        let body = GraphBody {
            content: "  a < b & c  ".to_owned(),
            content_type: Some("text".to_owned()),
        };

        assert_eq!(body_text(body), "a < b & c");
    }
}
