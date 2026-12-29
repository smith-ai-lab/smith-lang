//! Ancestor `project.smith` root discovery for `smith build`, `smith run`,
//! `smith check`, and `smith test`, plus fallback to the current working
//! directory when no `project.smith` exists.

use std::path::PathBuf;

use smith::target::Target;

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "check_directory_reports_errors_and_refuses_empty_folder",
        check_directory_reports_errors_and_refuses_empty_folder,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "ancestor_project_root_resolves_shared_modules_for_build_check_run_and_test",
        ancestor_project_root_resolves_shared_modules_for_build_check_run_and_test,
    ),
    (
        "without_project_smith_commands_fall_back_to_current_directory",
        without_project_smith_commands_fall_back_to_current_directory,
    ),
];

fn write_tree(label: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = folder(label);
    for (rel, content) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    dir
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn ancestor_project_root_resolves_shared_modules_for_build_check_run_and_test() {
    let repo = write_tree(
        "ancestor-root",
        &[
            (
                "wasm/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"apps\")\n",
            ),
            (
                "wasm/a2ui/card.smith",
                "pub fn card(title: str) -> str <Alloc> { \"card:{title}\" }\n",
            ),
            (
                "wasm/goals/main.smith",
                "use a2ui.card (card)\nuse std.console (Console, print)\n\npub fn label() -> str <Alloc> { card(\"goals\") }\n\nfn main() <Console, Alloc> {\n  print(label())\n}\n",
            ),
            (
                "wasm/goals/main_test.smith",
                "use a2ui.card (card)\nuse goals.main (label)\nuse std.test (Failed, expect)\n\nfn test_goals_card() -> Result[(), Failed] <Alloc> {\n  expect { label() == card(\"goals\") }\n}\n",
            ),
            (
                "wasm/groceries/main.smith",
                "use a2ui.card (card)\nuse std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  print(card(\"groceries\"))\n}\n",
            ),
            (
                "wasm/groceries/main_test.smith",
                "use a2ui.card (card)\nuse std.test (Failed, expect)\n\nfn test_groceries_card() -> Result[(), Failed] <Alloc> {\n  expect { card(\"groceries\") == \"card:groceries\" }\n}\n",
            ),
        ],
    );

    // From the parent repo root (no project.smith at repo root):
    let built = smith(&repo, &["build", "wasm/goals/main.smith"]);
    assert!(built.status.success(), "{}", stderr(&built));

    let checked_file = smith(&repo, &["check", "wasm/goals/main.smith"]);
    assert!(checked_file.status.success(), "{}", stderr(&checked_file));

    let checked_subdir = smith(&repo, &["check", "wasm/goals"]);
    assert!(
        checked_subdir.status.success(),
        "{}",
        stderr(&checked_subdir)
    );

    let checked_root = smith(&repo, &["check", "wasm/"]);
    assert!(checked_root.status.success(), "{}", stderr(&checked_root));

    if Target::host().is_some() {
        let ran = smith(&repo, &["run", "wasm/goals/main.smith"]);
        assert!(ran.status.success(), "{}", stderr(&ran));
        assert_eq!(stdout(&ran), "card:goals\n");
    }

    let tested_subdir = smith(&repo, &["test", "wasm/goals"]);
    assert!(
        tested_subdir.status.success(),
        "{}{}",
        stdout(&tested_subdir),
        stderr(&tested_subdir)
    );
    let subdir_out = stdout(&tested_subdir);
    assert!(
        subdir_out.contains("passed goals/main_test.smith test_goals_card"),
        "{subdir_out}"
    );
    assert!(
        !subdir_out.contains("groceries"),
        "expected only wasm/goals tests:\n{subdir_out}"
    );

    let tested_file = smith(&repo, &["test", "wasm/goals/main_test.smith"]);
    assert!(
        tested_file.status.success(),
        "{}{}",
        stdout(&tested_file),
        stderr(&tested_file)
    );
    assert!(
        stdout(&tested_file).contains("passed goals/main_test.smith test_goals_card"),
        "{}",
        stdout(&tested_file)
    );

    let tested_all = smith(&repo, &["test", "wasm/"]);
    assert!(
        tested_all.status.success(),
        "{}{}",
        stdout(&tested_all),
        stderr(&tested_all)
    );
    let all_out = stdout(&tested_all);
    assert!(
        all_out.contains("passed goals/main_test.smith test_goals_card"),
        "{all_out}"
    );
    assert!(
        all_out.contains("passed groceries/main_test.smith test_groceries_card"),
        "{all_out}"
    );

    // From inside a nested subdirectory below wasm/project.smith:
    let goals_dir = repo.join("wasm/goals");
    let checked_here = smith(&goals_dir, &["check"]);
    assert!(checked_here.status.success(), "{}", stderr(&checked_here));

    let built_here = smith(&goals_dir, &["build"]);
    assert!(built_here.status.success(), "{}", stderr(&built_here));

    if Target::host().is_some() {
        let ran_here = smith(&goals_dir, &["run"]);
        assert!(ran_here.status.success(), "{}", stderr(&ran_here));
        assert_eq!(stdout(&ran_here), "card:goals\n");
    }

    let tested_here = smith(&goals_dir, &["test"]);
    assert!(
        tested_here.status.success(),
        "{}{}",
        stdout(&tested_here),
        stderr(&tested_here)
    );
    let here_out = stdout(&tested_here);
    assert!(
        here_out.contains("passed goals/main_test.smith test_goals_card"),
        "{here_out}"
    );
    assert!(
        here_out.contains("passed groceries/main_test.smith test_groceries_card"),
        "{here_out}"
    );
}

fn without_project_smith_commands_fall_back_to_current_directory() {
    let dir = write_tree(
        "fallback-cwd",
        &[
            ("shared/util.smith", "pub fn greet() -> str { \"hi\" }\n"),
            (
                "app/main.smith",
                "use shared.util (greet)\nuse std.console (Console, print)\n\nfn main() <Console> {\n  print(greet())\n}\n",
            ),
            (
                "app/main_test.smith",
                "use shared.util (greet)\nuse std.test (Failed, expect)\n\nfn test_greet() -> Result[(), Failed] {\n  expect { greet() == \"hi\" }\n}\n",
            ),
        ],
    );

    let checked = smith(&dir, &["check", "app/main.smith"]);
    assert!(checked.status.success(), "{}", stderr(&checked));

    let built = smith(&dir, &["build", "app/main.smith"]);
    assert!(built.status.success(), "{}", stderr(&built));

    if Target::host().is_some() {
        let ran = smith(&dir, &["run", "app/main.smith"]);
        assert!(ran.status.success(), "{}", stderr(&ran));
        assert_eq!(stdout(&ran), "hi\n");
    }

    let tested = smith(&dir, &["test", "app/main_test.smith"]);
    assert!(
        tested.status.success(),
        "{}{}",
        stdout(&tested),
        stderr(&tested)
    );
    assert!(
        stdout(&tested).contains("passed app/main_test.smith test_greet"),
        "{}",
        stdout(&tested)
    );
}

fn check_directory_reports_errors_and_refuses_empty_folder() {
    let dir = write_tree(
        "check-dir-errors",
        &[
            (
                "wasm/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"apps\")\n",
            ),
            (
                "wasm/bad/main.smith",
                "fn main() {\n  x: u64 = true\n  _ = x\n}\n",
            ),
        ],
    );
    let checked = smith(&dir, &["check", "wasm/"]);
    assert!(!checked.status.success());
    assert!(stderr(&checked).contains("bad/main.smith"), "{}", stderr(&checked));

    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let checked_empty = smith(&dir, &["check", "empty"]);
    assert!(!checked_empty.status.success());
    assert!(
        stderr(&checked_empty).contains("empty"),
        "{}",
        stderr(&checked_empty)
    );
}
