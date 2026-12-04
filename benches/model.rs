//! Benchmarks for the model queries the UI runs whenever data, view, sort or search change, and
//! for device sync.
//!
//! Run with `cargo bench`. Budget: every query must finish in under 1 ms for 10,000 tasks,
//! a small fraction of one 60 Hz frame (16.7 ms).

// `black_box` hides values from the optimizer so it cannot skip the work being measured.
use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use jiff::Timestamp;
use jiff::civil::date;
use tickforge::model::{
    DeviceId, ListId, Reminder, SortOrder, TodoData, View, ViewCounts, ViewTasks,
    contains_ignore_case,
};

/// Number of tasks in the benchmark data set (far more than a typical user has).
const TASK_COUNT: usize = 10_000;
/// Number of user lists the tasks are spread over.
const LIST_COUNT: usize = 20;

/// Build a realistic mix of open, done, important, planned and My Day tasks.
fn sample_data() -> (TodoData, ListId) {
    let mut data = TodoData::default();
    let lists: Vec<ListId> = (0..LIST_COUNT)
        .map(|number| data.add_list(&format!("List {number}")))
        .collect();
    let today = date(2026, 1, 15);
    for number in 0..TASK_COUNT {
        let task = data
            .add_task(
                lists[number % LIST_COUNT],
                &format!("Task {number}: pick up groceries and post"),
                Timestamp::UNIX_EPOCH,
            )
            .expect("list exists");
        task.important = number % 7 == 0;
        // `then_some` turns a bool into an Option: Some(value) if true, None if false.
        task.due = (number % 3 == 0).then_some(date(2026, 1, 1 + (number % 28) as i8));
        task.my_day = (number % 11 == 0).then_some(today);
        task.reminder = (number % 5 == 0).then(|| Reminder::new(today.at(9, 0, 0, 0)));
        if number % 4 == 0 {
            task.set_done(true, Timestamp::UNIX_EPOCH);
        }
    }
    (data, lists[0])
}

fn bench_model(criterion: &mut Criterion) {
    let (data, first_list) = sample_data();
    let today = date(2026, 1, 15);
    let mut view = ViewTasks::default();
    let mut counts = ViewCounts::default();

    let cases = [
        (
            "collect_view/all_created",
            View::All,
            "",
            SortOrder::Created,
        ),
        ("collect_view/all_manual", View::All, "", SortOrder::Manual),
        (
            "collect_view/all_alphabetical",
            View::All,
            "",
            SortOrder::Alphabetical,
        ),
        (
            "collect_view/planned",
            View::Planned,
            "",
            SortOrder::DueDate,
        ),
        (
            "collect_view/list_importance",
            View::List(first_list),
            "",
            SortOrder::Importance,
        ),
        (
            "collect_view/search",
            View::All,
            "task 99",
            SortOrder::Created,
        ),
    ];
    for (name, which, query, sort) in cases {
        criterion.bench_function(name, |bencher| {
            bencher.iter(|| data.collect_view(which, black_box(query), today, sort, &mut view));
        });
    }

    criterion.bench_function("count_views", |bencher| {
        bencher.iter(|| data.count_views(black_box(today), &mut counts));
    });

    // Re-run after every change to find when to wake up for the next reminder.
    criterion.bench_function("next_reminder", |bencher| {
        bencher.iter(|| black_box(&data).next_reminder());
    });

    let long_text = "Remember to ".repeat(50) + "buy MILK";
    criterion.bench_function("contains_ignore_case/ascii_600b", |bencher| {
        bencher.iter(|| contains_ignore_case(black_box(&long_text), black_box("milk")));
    });
}

/// A copy with spare room in its task vector, as a running app's data has after its first
/// growth. A plain clone is sized exactly, so the first added task would copy all of it.
fn with_room(data: &TodoData) -> TodoData {
    let mut copy = data.clone();
    let inbox = copy.inbox();
    let id = copy
        .add_task(inbox, "grow", Timestamp::now())
        .expect("inbox exists")
        .id();
    copy.remove_task(id).expect("just added");
    copy
}

/// Benchmarks for device sync: what each save and each incoming file costs.
fn bench_sync(criterion: &mut Criterion) {
    let (mut data, _) = sample_data();
    data.set_device(DeviceId::new(1));
    let mut baseline = data.clone();
    data.stamp_changes(&mut baseline, Timestamp::now());

    // One edit since the last save, the common case. `iter_batched_ref` hands each run fresh
    // copies, made outside the timed part.
    let mut edited = data.clone();
    edited.tasks_mut()[TASK_COUNT / 2]
        .title
        .push_str(" (edited)");
    criterion.bench_function("sync/stamp_changes_one_edit", |bencher| {
        bencher.iter_batched_ref(
            || (edited.clone(), baseline.clone()),
            |(data, baseline)| data.stamp_changes(black_box(baseline), Timestamp::now()),
            BatchSize::LargeInput,
        );
    });
    // A task added since the last save, which rebuilds the baseline.
    let mut added = data.clone();
    let inbox = added.inbox();
    added
        .add_task(inbox, "New task", Timestamp::now())
        .expect("inbox exists");
    criterion.bench_function("sync/stamp_changes_one_added", |bencher| {
        bencher.iter_batched_ref(
            || (added.clone(), with_room(&baseline)),
            |(data, baseline)| data.stamp_changes(black_box(baseline), Timestamp::now()),
            BatchSize::LargeInput,
        );
    });

    // Another device's file with one task edited there.
    let mut theirs = data.clone();
    theirs.set_device(DeviceId::new(2));
    let mut their_baseline = theirs.clone();
    theirs.tasks_mut()[TASK_COUNT / 3].important ^= true;
    theirs.stamp_changes(&mut their_baseline, Timestamp::now());
    criterion.bench_function("sync/merge_one_change", |bencher| {
        bencher.iter_batched_ref(
            || data.clone(),
            |data| data.merge(black_box(&theirs)),
            BatchSize::LargeInput,
        );
    });
    // Another device's file with one task added there.
    let mut theirs = data.clone();
    theirs.set_device(DeviceId::new(2));
    let mut their_baseline = theirs.clone();
    theirs
        .add_task(inbox, "Their task", Timestamp::now())
        .expect("inbox exists");
    theirs.stamp_changes(&mut their_baseline, Timestamp::now());
    criterion.bench_function("sync/merge_one_added", |bencher| {
        bencher.iter_batched_ref(
            || with_room(&data),
            |data| data.merge(black_box(&theirs)),
            BatchSize::LargeInput,
        );
    });
}

// These macros generate the `main` function that runs the benchmark group.
criterion_group!(benches, bench_model, bench_sync);
criterion_main!(benches);
