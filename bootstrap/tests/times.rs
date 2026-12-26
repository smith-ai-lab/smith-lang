//! The times that tests take on the wall, which `.github/check-times.sh`
//! compares with each test's own history and `.github/report-times.sh` reports,
//! tested here without GitHub.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "a_test_near_its_median_passes",
        a_test_near_its_median_passes,
    ),
    (
        "a_slow_test_is_run_again_and_fails_only_when_slow_both_times",
        a_slow_test_is_run_again_and_fails_only_when_slow_both_times,
    ),
    (
        "a_test_over_twice_its_median_by_100_ms_or_less_is_not_slow",
        a_test_over_twice_its_median_by_100_ms_or_less_is_not_slow,
    ),
    (
        "a_test_with_fewer_than_five_times_is_never_slow",
        a_test_with_fewer_than_five_times_is_never_slow,
    ),
    (
        "the_median_is_of_the_last_twenty_times",
        the_median_is_of_the_last_twenty_times,
    ),
    (
        "a_run_slower_than_usual_as_a_whole_makes_no_test_slow_but_one_slow_against_it",
        a_run_slower_than_usual_as_a_whole_makes_no_test_slow_but_one_slow_against_it,
    ),
    (
        "the_report_lists_the_slowest_tests_and_the_suite_for_each_week",
        the_report_lists_the_slowest_tests_and_the_suite_for_each_week,
    ),
    (
        "a_merge_marked_as_taking_more_time_begins_the_history_of_each_test_it_made_slow_and_of_no_other",
        a_merge_marked_as_taking_more_time_begins_the_history_of_each_test_it_made_slow_and_of_no_other,
    ),
    (
        "two_slow_merges_in_a_row_begin_a_history_and_one_does_not",
        two_slow_merges_in_a_row_begin_a_history_and_one_does_not,
    ),
    (
        "a_history_with_a_slow_merge_now_and_then_begins_nothing",
        a_history_with_a_slow_merge_now_and_then_begins_nothing,
    ),
    (
        "a_description_takes_more_time_only_with_a_line_that_starts_so_and_gives_a_reason",
        a_description_takes_more_time_only_with_a_line_that_starts_so_and_gives_a_reason,
    ),
    (
        "a_noisy_test_tolerates_routine_upper_tail_jitter_but_fails_a_genuine_slowdown",
        a_noisy_test_tolerates_routine_upper_tail_jitter_but_fails_a_genuine_slowdown,
    ),
    (
        "the_harness_runs_with_test_threads_one_and_slow_tests_passes_it_on_retry",
        the_harness_runs_with_test_threads_one_and_slow_tests_passes_it_on_retry,
    ),
];

fn github() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../.github")
}

/// What a script of `.github` prints and whether it passes, given the files
/// that the arguments after its name name, written as `(name, text)` first.
fn run(script: &str, files: &[(&str, String)], arguments: &[&str]) -> (bool, String) {
    let dir = crate::scratch::path("times");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let mut command = Command::new("sh");
    command.arg(github().join(script));
    for argument in arguments {
        command.arg(if files.iter().any(|(name, _)| name == argument) {
            dir.join(argument).display().to_string()
        } else if *argument == "." {
            dir.display().to_string()
        } else {
            argument.to_string()
        });
    }
    let output = crate::clock::output_within(&mut command, false).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// A history of `merges` merges in which each test took the times it is given.
fn history(merges: usize, tests: &[(&str, u64)]) -> String {
    let mut text = String::from("commit,date,test,milliseconds\n");
    for merge in 0..merges {
        for (name, time) in tests {
            text += &format!("c{merge},2026-11-01,{name},{time}\n");
        }
    }
    text
}

/// A history of merges, each the times of the tests and whether it is
/// marked as taking more time, as the `times` workflow writes it.
fn merges(all: &[(bool, &[(&str, u64)])]) -> String {
    let mut text = String::from("commit,date,test,milliseconds\n");
    for (merge, (marked, tests)) in all.iter().enumerate() {
        if *marked {
            text += &format!("m{merge},2026-11-01,,Takes more time.\n");
        }
        for (name, time) in tests.iter() {
            text += &format!("m{merge},2026-11-01,{name},{time}\n");
        }
    }
    text
}

/// The tests that `check-times.sh` names slow in a run of the times, against
/// the history.
fn slow_in(past: &str, now: &str) -> String {
    let (passed, said) = run("check-times.sh", &[("h", past.to_string()), ("t", now.to_string())], &["h", "t"]);
    assert!(passed, "{said}");
    said
}

fn a_test_near_its_median_passes() {
    let past = history(10, &[("a", 1000), ("b", 40)]);
    let now = "a,1900\nb,100\nnew,50000\n".to_string();
    let (passed, said) = run("check-times.sh", &[("h", past), ("t", now.clone())], &["h", "t", "t"]);
    assert!(passed, "{said}");
    assert!(said.starts_with("No test takes"), "{said}");
}

fn a_slow_test_is_run_again_and_fails_only_when_slow_both_times() {
    let past = history(10, &[("a", 1000), ("b", 40), ("c", 400)]);
    let first = "a,2500\nb,300\nc,5000\n".to_string();
    let files = |second: &str| {
        [("h", past.clone()), ("t", first.clone()), ("u", second.to_string())]
    };
    // What is run again is what is slow.
    let (passed, said) = run("check-times.sh", &files(""), &["h", "t"]);
    assert!(passed);
    assert_eq!(said, "a\nb\nc\n");
    // Slow once is not slow.
    let (passed, said) = run("check-times.sh", &files("a,1000\nb,40\nc,400\n"), &["h", "t", "u"]);
    assert!(passed, "{said}");
    // Slow twice is, and the check names the test, both times, and the median.
    let (passed, said) = run("check-times.sh", &files("a,3000\nb,50\nc,6000\n"), &["h", "t", "u"]);
    assert!(!passed, "{said}");
    assert!(said.contains("- a: 2500 ms and 3000 ms, where the median of its last times is 1000 ms"), "{said}");
    assert!(said.contains("- c: 5000 ms and 6000 ms, where the median of its last times is 400 ms"), "{said}");
    assert!(!said.contains("- b:"), "{said}");
}

fn a_test_over_twice_its_median_by_100_ms_or_less_is_not_slow() {
    let past = history(10, &[("a", 40)]);
    for (now, slow) in [("a,140\n", false), ("a,141\n", true), ("a,80\n", false)] {
        let (_, said) = run("check-times.sh", &[("h", past.clone()), ("t", now.into())], &["h", "t"]);
        assert_eq!(!said.is_empty(), slow, "{now}: {said}");
    }
    // Twice the median exactly is not more than twice.
    let past = history(10, &[("a", 1000)]);
    let (_, said) = run("check-times.sh", &[("h", past), ("t", "a,2000\n".into())], &["h", "t"]);
    assert_eq!(said, "");
}

fn a_test_with_fewer_than_five_times_is_never_slow() {
    for merges in 0..5 {
        let past = history(merges, &[("a", 10)]);
        let (_, said) = run("check-times.sh", &[("h", past), ("t", "a,100000\n".into())], &["h", "t"]);
        assert_eq!(said, "", "{merges} times");
    }
    let past = history(5, &[("a", 10)]);
    let (_, said) = run("check-times.sh", &[("h", past), ("t", "a,100000\n".into())], &["h", "t"]);
    assert_eq!(said, "a\n");
}

fn the_median_is_of_the_last_twenty_times() {
    // Thirty merges at 1000 ms and then twenty at 100 ms: the old times are
    // not the history.
    let mut past = history(30, &[("a", 1000)]);
    past += &history(20, &[("a", 100)])["commit,date,test,milliseconds\n".len()..];
    let (_, said) = run("check-times.sh", &[("h", past), ("t", "a,500\n".into())], &["h", "t"]);
    assert_eq!(said, "a\n");
}

fn a_run_slower_than_usual_as_a_whole_makes_no_test_slow_but_one_slow_against_it() {
    // Sixty tests of 100 ms to 690 ms, and a run in which every one takes
    // `factor` times as long, and the test `t7` `extra` times that again.
    let usual: Vec<(String, u64)> = (0..60).map(|k| (format!("t{k}"), 100 + 10 * k)).collect();
    let named: Vec<(&str, u64)> = usual.iter().map(|(n, t)| (n.as_str(), *t)).collect();
    let past = history(10, &named);
    let run_at = |factor: u64, extra: u64| -> String {
        (usual.iter())
            .map(|(n, t)| format!("{n},{}\n", t * factor * if n == "t7" { extra } else { 1 }))
            .collect()
    };
    for factor in [1, 3] {
        let (_, said) = run("check-times.sh", &[("h", past.clone()), ("t", run_at(factor, 1))], &["h", "t"]);
        assert_eq!(said, "", "every test {factor} times as long");
        let (_, said) = run("check-times.sh", &[("h", past.clone()), ("t", run_at(factor, 5))], &["h", "t"]);
        assert_eq!(said, "t7\n", "every test {factor} times as long, and t7 five times that");
        let files = [("h", past.clone()), ("t", run_at(factor, 5)), ("u", format!("t7,{}\n", 170 * factor * 5))];
        let (passed, said) = run("check-times.sh", &files, &["h", "t", "u"]);
        assert!(!passed, "{said}");
        assert!(said.contains(&format!("This run is {factor} times as slow as usual")), "{said}");
        assert!(said.contains("- t7: "), "{said}");
    }
}

fn the_report_lists_the_slowest_tests_and_the_suite_for_each_week() {
    let mut text = String::from("commit,date,test,milliseconds\n");
    // 2026-11-02 is a Monday, so the first two merges are a week and the next is another.
    for (commit, date, a, b) in [("c1", "2026-11-02", 1500, 50), ("c2", "2026-11-08", 1500, 70), ("c3", "2026-11-09", 1500, 90)] {
        text += &format!("{commit},{date},a,{a}\n{commit},{date},b,{b}\n");
    }
    // A merge that is marked as taking more time is the same merge, and the
    // line that marks it names no test.
    text = text.replace("c2,2026-11-08,a", "c2,2026-11-08,,Takes more time.\nc2,2026-11-08,a");
    let files = [("ubuntu-latest.csv", text)];
    let (passed, said) = run("report-times.sh", &files, &["report", "."]);
    assert!(passed, "{said}");
    assert!(said.contains("## ubuntu-latest"), "{said}");
    assert!(said.find("| a | 1500 |").unwrap() < said.find("| b | 70 |").unwrap(), "{said}");
    assert!(said.contains("| 2026-W45 | 2 | 1.6 |"), "{said}");
    assert!(said.contains("| 2026-W46 | 1 | 1.6 |"), "{said}");
    let (passed, said) = run("report-times.sh", &files, &["over", ".", "ubuntu-latest", "1000"]);
    assert!(passed);
    assert_eq!(said, "a\n");
}

fn a_merge_marked_as_taking_more_time_begins_the_history_of_each_test_it_made_slow_and_of_no_other() {
    // Ten merges of `a` at 40 ms and `b` at 1000, and a marked one that made
    // `a` 300 ms and left `b` as it was, and five more like it.
    let before: &[(&str, u64)] = &[("a", 40), ("b", 1000)];
    let after: &[(&str, u64)] = &[("a", 300), ("b", 1000)];
    let mut all = vec![(false, before); 10];
    all.push((true, after));
    all.extend(vec![(false, after); 5]);
    let past = merges(&all);
    // `a` is compared with 300 ms, and `b` with all of its times.
    assert_eq!(slow_in(&past, "a,320\nb,1000\n"), "");
    assert_eq!(slow_in(&past, "a,700\nb,2500\n"), "a\nb\n");
    // Without the mark, the six slow merges are slow merges in a row, and `a`
    // is begun again at the first of them, as the mark began it.
    all[10].0 = false;
    assert_eq!(slow_in(&merges(&all), "a,320\n"), "");
    // A mark begins the history at once: one merge after it, the test has
    // fewer than five times, so it is never slow.
    let mut once = vec![(false, before); 10];
    once.push((true, after));
    assert_eq!(slow_in(&merges(&once), "a,320\nb,1000\n"), "");
    // Unmarked, the one slow merge is noise, and the test is still slow.
    once[10].0 = false;
    assert_eq!(slow_in(&merges(&once), "a,320\nb,1000\n"), "a\n");
}

fn two_slow_merges_in_a_row_begin_a_history_and_one_does_not() {
    let usual: &[(&str, u64)] = &[("a", 40)];
    let slow: &[(&str, u64)] = &[("a", 300)];
    // Two in a row: the test has two times now, and is never slow.
    let mut all = vec![(false, usual); 10];
    all.extend([(false, slow), (false, slow)]);
    assert_eq!(slow_in(&merges(&all), "a,320\n"), "");
    // Three more, and it is compared with them, and slow only against them.
    all.extend(vec![(false, slow); 3]);
    assert_eq!(slow_in(&merges(&all), "a,320\n"), "");
    assert_eq!(slow_in(&merges(&all), "a,700\n"), "a\n");
    // One alone, last or between usual ones, begins nothing.
    let mut one = vec![(false, usual); 10];
    one.push((false, slow));
    assert_eq!(slow_in(&merges(&one), "a,320\n"), "a\n");
    one.extend(vec![(false, usual); 3]);
    assert_eq!(slow_in(&merges(&one), "a,320\n"), "a\n");
    // Two slow merges with a usual one between are two of one each.
    let mut apart = vec![(false, usual); 10];
    apart.extend([(false, slow), (false, usual), (false, slow)]);
    assert_eq!(slow_in(&merges(&apart), "a,320\n"), "a\n");
}

fn a_history_with_a_slow_merge_now_and_then_begins_nothing() {
    // Forty merges of 40 ms, one in four of them 250 ms: no two in a row.
    let usual: &[(&str, u64)] = &[("a", 40)];
    let spike: &[(&str, u64)] = &[("a", 250)];
    let all: Vec<(bool, &[(&str, u64)])> = (0..40).map(|k| (false, if k % 4 == 3 { spike } else { usual })).collect();
    let past = merges(&all);
    assert_eq!(slow_in(&past, "a,300\n"), "a\n");
    assert_eq!(slow_in(&past, "a,100\n"), "");
}

fn a_description_takes_more_time_only_with_a_line_that_starts_so_and_gives_a_reason() {
    for (description, takes) in [
        ("Fixes a thing.\n\nTakes more time. Checking std.jsonrpc costs 60 ms.\n", true),
        ("Takes more time. A reason, ended by Windows.\r\n", true),
        ("Takes more time.\n", false),
        ("It takes more time. A reason.\n", false),
        ("", false),
    ] {
        let (said, _) = run("takes-more-time.sh", &[("d", description.to_string())], &["d"]);
        assert_eq!(said, takes, "{description:?}");
    }
    let (said, _) = run("takes-more-time.sh", &[], &["no such file"]);
    assert!(!said);
}

fn a_noisy_test_tolerates_routine_upper_tail_jitter_but_fails_a_genuine_slowdown() {
    // Twenty merges where `noisy` naturally fluctuates from 600 ms to 1500 ms
    // around an 850 ms median (75th percentile 1150 ms), while `stable` is
    // steady at 850 ms.
    let noisy_times: [u64; 20] = [
        600, 630, 670, 700, 730, 760, 790, 810, 830, 845, 855, 900, 960, 1050, 1150, 1250, 1320,
        1380, 1450, 1500,
    ];
    let mut past = String::from("commit,date,test,milliseconds\n");
    for (merge, time) in noisy_times.iter().enumerate() {
        past += &format!("c{merge},2026-11-01,noisy,{time}\n");
        past += &format!("c{merge},2026-11-01,stable,850\n");
    }
    // Routine upper-tail jitter (~1900 ms) is over 2 * median (1700 ms) but
    // within 2 * upper quartile (2300 ms), so `noisy` is not flagged, while
    // `stable` at the same time is still flagged.
    assert_eq!(slow_in(&past, "noisy,1900\n"), "");
    assert_eq!(slow_in(&past, "stable,1900\n"), "stable\n");
    // A genuine slowdown well above the noisy test's tail fails when slow in
    // both runs.
    let files = [
        ("h", past),
        ("t", "noisy,3000\n".to_string()),
        ("u", "noisy,3100\n".to_string()),
    ];
    let (passed, said) = run("check-times.sh", &files, &["h", "t", "u"]);
    assert!(!passed, "{said}");
    assert!(
        said.contains("- noisy: 3000 ms and 3100 ms, where the median of its last times is 850 ms"),
        "{said}"
    );
}

fn the_harness_runs_with_test_threads_one_and_slow_tests_passes_it_on_retry() {
    for flag in ["--test-threads=1", "--test-threads=0"] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            flag,
            "a_description_takes_more_time_only_with_a_line_that_starts_so_and_gives_a_reason",
        ]);
        let output = crate::clock::output_within(&mut command, false).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{flag}: {stdout}");
        assert!(stdout.contains("1 passed, 0 failed"), "{flag}: {stdout}");
    }
    let script = std::fs::read_to_string(github().join("slow-tests.sh")).unwrap();
    assert!(
        script.contains("--test-threads=1"),
        "slow-tests.sh must pass --test-threads=1 on retry"
    );
}
