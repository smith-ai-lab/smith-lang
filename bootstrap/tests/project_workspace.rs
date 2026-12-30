//! Multi-package `Local(path:, alias:)` dependencies and `Workspace(members: [...])`
//! support in `project.smith`.

use std::path::PathBuf;

use smith::target::Target;

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "project_local_transitive_dependencies_and_isolation",
        project_local_transitive_dependencies_and_isolation,
    ),
    (
        "project_local_cycle_missing_and_duplicate_prefix_alias",
        project_local_cycle_missing_and_duplicate_prefix_alias,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "project_local_dependency_check_build_run_and_test",
        project_local_dependency_check_build_run_and_test,
    ),
    (
        "project_workspace_check_build_and_test_in_topological_order",
        project_workspace_check_build_and_test_in_topological_order,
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

fn project_local_dependency_check_build_run_and_test() {
    let repo = write_tree(
        "local-dep-basic",
        &[
            (
                "a2ui/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"a2ui\")\n",
            ),
            (
                "a2ui/card.smith",
                "pub fn card(title: str) -> str <Alloc> { \"card:{title}\" }\n",
            ),
            (
                "goals/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"goals\",\n  local: [Local(path: \"../a2ui\")],\n)\n",
            ),
            (
                "goals/main.smith",
                "use a2ui.card (card)\nuse std.console (Console, print)\n\npub fn label() -> str <Alloc> { card(\"goals\") }\n\nfn main() <Console, Alloc> {\n  print(label())\n}\n",
            ),
            (
                "goals/main_test.smith",
                "use a2ui.card (card)\nuse main (label)\nuse std.test (Failed, expect)\n\nfn test_goals_card() -> Result[(), Failed] <Alloc> {\n  expect { label() == card(\"goals\") }\n}\n",
            ),
        ],
    );

    let a2ui_dir = repo.join("a2ui");
    let goals_dir = repo.join("goals");

    // Library package with no main.smith checks cleanly.
    let checked_lib = smith(&a2ui_dir, &["check"]);
    assert!(checked_lib.status.success(), "{}", stderr(&checked_lib));

    // Consumer package checks, builds, runs, and tests cleanly.
    let checked = smith(&goals_dir, &["check"]);
    assert!(checked.status.success(), "{}", stderr(&checked));

    let built = smith(&goals_dir, &["build"]);
    assert!(built.status.success(), "{}", stderr(&built));

    if Target::host().is_some() {
        let ran = smith(&goals_dir, &["run"]);
        assert!(ran.status.success(), "{}", stderr(&ran));
        assert_eq!(stdout(&ran), "card:goals\n");
    }

    let tested = smith(&goals_dir, &["test"]);
    assert!(
        tested.status.success(),
        "{}{}",
        stdout(&tested),
        stderr(&tested)
    );
    assert!(
        stdout(&tested).contains("passed main_test.smith test_goals_card"),
        "{}",
        stdout(&tested)
    );

    // Also works when invoked from the parent repo root by path.
    let checked_from_root = smith(&repo, &["check", "goals/main.smith"]);
    assert!(
        checked_from_root.status.success(),
        "{}",
        stderr(&checked_from_root)
    );
}

fn project_local_transitive_dependencies_and_isolation() {
    let repo = write_tree(
        "local-dep-transitive-isolation",
        &[
            (
                "theme/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"theme\")\n",
            ),
            (
                "theme/colors.smith",
                "pub fn primary() -> str { \"blue\" }\n",
            ),
            (
                "a2ui/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"a2ui\",\n  local: [Local(path: \"../theme\")],\n)\n",
            ),
            (
                "a2ui/card.smith",
                "use theme.colors (primary)\n\npub fn styled_card(title: str) -> str <Alloc> { \"{primary()}:{title}\" }\n",
            ),
            (
                "groceries/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"groceries\")\n",
            ),
            (
                "groceries/cart.smith",
                "pub fn secret_item() -> str { \"apples\" }\n",
            ),
            (
                "goals/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"goals\",\n  local: [Local(path: \"../a2ui\")],\n)\n",
            ),
            (
                "goals/main.smith",
                "use a2ui.card (styled_card)\nuse std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  print(styled_card(\"ok\"))\n}\n",
            ),
            (
                "goals_bad/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"goals_bad\",\n  local: [Local(path: \"../a2ui\")],\n)\n",
            ),
            (
                "goals_bad/main.smith",
                "use groceries.cart (secret_item)\nuse std.console (Console, print)\n\nfn main() <Console> {\n  print(secret_item())\n}\n",
            ),
        ],
    );

    // Transitive local dep (goals -> a2ui -> theme) checks cleanly.
    let checked_ok = smith(&repo.join("goals"), &["check"]);
    assert!(checked_ok.status.success(), "{}", stderr(&checked_ok));

    // Undeclared sibling package (groceries) is refused (compile-time isolation).
    let checked_bad = smith(&repo.join("goals_bad"), &["check"]);
    assert!(
        !checked_bad.status.success(),
        "expected undeclared sibling import to be refused"
    );
    assert!(
        stderr(&checked_bad).contains("groceries"),
        "{}",
        stderr(&checked_bad)
    );
}

fn project_local_cycle_missing_and_duplicate_prefix_alias() {
    // 1. Cycle: pkg_a -> pkg_b -> pkg_a
    let cycle_repo = write_tree(
        "local-dep-cycle",
        &[
            (
                "pkg_a/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(name: \"pkg_a\", local: [Local(path: \"../pkg_b\")])\n",
            ),
            ("pkg_a/main.smith", "fn main() {}\n"),
            (
                "pkg_b/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(name: \"pkg_b\", local: [Local(path: \"../pkg_a\")])\n",
            ),
            ("pkg_b/lib.smith", "pub fn ping() -> str { \"pong\" }\n"),
        ],
    );
    let cycled = smith(&cycle_repo.join("pkg_a"), &["check"]);
    assert!(!cycled.status.success(), "expected cycle to be refused");
    let cycle_err = stderr(&cycled);
    assert!(cycle_err.contains("cycle"), "{cycle_err}");
    assert!(cycle_err.contains("pkg_a"), "{cycle_err}");
    assert!(cycle_err.contains("pkg_b"), "{cycle_err}");

    // 2. Missing local path
    let missing_repo = write_tree(
        "local-dep-missing",
        &[
            (
                "app/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(name: \"app\", local: [Local(path: \"../nope\")])\n",
            ),
            ("app/main.smith", "fn main() {}\n"),
        ],
    );
    let missing = smith(&missing_repo.join("app"), &["check"]);
    assert!(!missing.status.success());
    assert!(stderr(&missing).contains("../nope"), "{}", stderr(&missing));

    // 3. Duplicate prefix collision refused, and resolved with `alias:`
    let dup_repo = write_tree(
        "local-dep-collision",
        &[
            (
                "v1/ui/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"ui\")\n",
            ),
            ("v1/ui/view.smith", "pub fn v1_tag() -> str { \"v1\" }\n"),
            (
                "v2/ui/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"ui\")\n",
            ),
            ("v2/ui/view.smith", "pub fn v2_tag() -> str { \"v2\" }\n"),
            (
                "app_collision/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"app_collision\",\n  local: [Local(path: \"../v1/ui\"), Local(path: \"../v2/ui\")],\n)\n",
            ),
            ("app_collision/main.smith", "fn main() {}\n"),
            (
                "app_aliased/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"app_aliased\",\n  local: [\n    Local(path: \"../v1/ui\"),\n    Local(path: \"../v2/ui\", alias: \"ui_v2\"),\n  ],\n)\n",
            ),
            (
                "app_aliased/main.smith",
                "use std.console (Console, print)\nuse ui.view (v1_tag)\nuse ui_v2.view (v2_tag)\n\nfn main() <Console, Alloc> {\n  print(\"{v1_tag()}-{v2_tag()}\")\n}\n",
            ),
        ],
    );
    let collided = smith(&dup_repo.join("app_collision"), &["check"]);
    assert!(!collided.status.success(), "expected collision to be refused");
    let col_err = stderr(&collided);
    assert!(col_err.contains("ui"), "{col_err}");
    assert!(col_err.contains("alias"), "{col_err}");

    let aliased = smith(&dup_repo.join("app_aliased"), &["check"]);
    assert!(aliased.status.success(), "{}", stderr(&aliased));
}

fn project_workspace_check_build_and_test_in_topological_order() {
    let repo = write_tree(
        "workspace-topo",
        &[
            (
                "apps/project.smith",
                "use std.project (Workspace)\n\nworkspace = Workspace(members: [\"goals\", \"groceries\", \"a2ui\"])\n",
            ),
            (
                "apps/a2ui/project.smith",
                "use std.project (Package)\n\npackage = Package(name: \"a2ui\")\n",
            ),
            (
                "apps/a2ui/card.smith",
                "pub fn card(title: str) -> str <Alloc> { \"card:{title}\" }\n",
            ),
            (
                "apps/a2ui/card_test.smith",
                "use card (card)\nuse std.test (Failed, expect)\n\nfn test_card() -> Result[(), Failed] <Alloc> {\n  expect { card(\"ok\") == \"card:ok\" }\n}\n",
            ),
            (
                "apps/goals/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"goals\",\n  local: [Local(path: \"../a2ui\")],\n)\n",
            ),
            (
                "apps/goals/main.smith",
                "use a2ui.card (card)\nuse std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  print(card(\"goals\"))\n}\n",
            ),
            (
                "apps/goals/main_test.smith",
                "use a2ui.card (card)\nuse std.test (Failed, expect)\n\nfn test_goals() -> Result[(), Failed] <Alloc> {\n  expect { card(\"goals\") == \"card:goals\" }\n}\n",
            ),
            (
                "apps/groceries/project.smith",
                "use std.project (Local, Package)\n\npackage = Package(\n  name: \"groceries\",\n  local: [Local(path: \"../a2ui\")],\n)\n",
            ),
            (
                "apps/groceries/main.smith",
                "use a2ui.card (card)\nuse std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  print(card(\"groceries\"))\n}\n",
            ),
            (
                "apps/groceries/main_test.smith",
                "use a2ui.card (card)\nuse std.test (Failed, expect)\n\nfn test_groceries() -> Result[(), Failed] <Alloc> {\n  expect { card(\"groceries\") == \"card:groceries\" }\n}\n",
            ),
        ],
    );

    let ws_root = repo.join("apps");

    // Workspace check, build, and test at root.
    let checked = smith(&ws_root, &["check"]);
    assert!(checked.status.success(), "{}", stderr(&checked));

    let built = smith(&ws_root, &["build"]);
    assert!(built.status.success(), "{}", stderr(&built));

    let tested = smith(&ws_root, &["test"]);
    assert!(
        tested.status.success(),
        "{}{}",
        stdout(&tested),
        stderr(&tested)
    );
    let out = stdout(&tested);
    let a2ui_pos = out
        .find("passed a2ui/card_test.smith test_card")
        .unwrap_or_else(|| panic!("missing a2ui test in:\n{out}"));
    let goals_pos = out
        .find("passed goals/main_test.smith test_goals")
        .unwrap_or_else(|| panic!("missing goals test in:\n{out}"));
    let groceries_pos = out
        .find("passed groceries/main_test.smith test_groceries")
        .unwrap_or_else(|| panic!("missing groceries test in:\n{out}"));
    assert!(
        a2ui_pos < goals_pos && a2ui_pos < groceries_pos,
        "expected dependency a2ui to run before dependents:\n{out}"
    );

    // Running inside a member folder still discovers that member's nearest project.smith.
    let goals_dir = ws_root.join("goals");
    let member_test = smith(&goals_dir, &["test"]);
    assert!(
        member_test.status.success(),
        "{}{}",
        stdout(&member_test),
        stderr(&member_test)
    );
    let member_out = stdout(&member_test);
    assert!(
        member_out.contains("passed main_test.smith test_goals"),
        "{member_out}"
    );
    assert!(
        !member_out.contains("groceries"),
        "expected only goals tests:\n{member_out}"
    );

    // Breaking a member causes workspace check to exit non-zero.
    std::fs::write(
        ws_root.join("a2ui/card.smith"),
        "pub fn card(title: str) -> str { 123 }\n",
    )
    .unwrap();
    let broken = smith(&ws_root, &["check"]);
    assert!(!broken.status.success());
    assert!(stderr(&broken).contains("card.smith"), "{}", stderr(&broken));
}
