//! Algorithm-only failed-deploy rules: which hooks a failure runs, and that a hook's command never
//! moves the world epoch or the world stamp.

use std::collections::BTreeMap;

use slipfork_world::{
    BootKind, BootStep, FailedHook, HookPhase, WorldPlan, WorldStamp, plan_epoch,
};

fn features() -> slipfork_forkfile::FeatureSet {
    slipfork_forkfile::compile_unrooted("# forkfile: 0.1\n")
        .expect("compile the empty fixture")
        .document
        .default_features()
}

fn step(kind: BootKind, image: Option<&str>, subject: &str, phase: Option<HookPhase>) -> BootStep {
    BootStep {
        kind,
        image: image.map(str::to_owned),
        subject: subject.to_owned(),
        phase,
        label: subject.to_owned(),
        command: Some(format!("run {subject}")),
        stamp: None,
        line: 1,
        setup_dir: None,
        deps: Vec::new(),
    }
}

fn hook(owner: &str, image: &str, command: &str) -> FailedHook {
    FailedHook {
        owner: owner.to_owned(),
        image: image.to_owned(),
        command: command.to_owned(),
        line: 3,
    }
}

/// The owners of the hooks a failure at `index` runs, in the order they run.
fn owners(plan: &WorldPlan, index: usize) -> Vec<&str> {
    plan.failed_deploy_for(index)
        .into_iter()
        .map(|hook| hook.owner.as_str())
        .collect()
}

#[test]
fn a_failed_deploy_command_never_moves_the_epoch_or_the_stamp() {
    let features = features();
    let base = WorldPlan {
        steps: vec![
            step(BootKind::Image, Some("app"), "app", None),
            step(BootKind::Service, Some("app"), "web", None),
        ],
        failed_deploy: vec![hook("web", "app", "echo first")],
        ..WorldPlan::default()
    };
    let mut edited = base.clone();
    edited.failed_deploy[0].command = "echo second".to_owned();
    assert_eq!(
        plan_epoch(&base, &features, &BTreeMap::new()),
        plan_epoch(&edited, &features, &BTreeMap::new()),
        "editing only a failed-deploy command must not move the world epoch"
    );
    assert_eq!(
        WorldStamp::checkpoint(&base, "epoch".to_owned()),
        WorldStamp::checkpoint(&edited, "epoch".to_owned()),
        "editing only a failed-deploy command must not change the stamp"
    );
}

#[test]
fn failed_deploy_hooks_follow_the_failing_steps_image() {
    let plan = WorldPlan {
        steps: vec![
            step(BootKind::Image, Some("app"), "app", None),
            step(BootKind::Service, Some("app"), "web", None),
            step(BootKind::Resource, None, "pg", None),
            step(BootKind::Service, Some("other"), "worker", None),
        ],
        failed_deploy: vec![
            hook("web", "app", "echo web"),
            hook("other", "other", "echo other"),
            hook("app", "app", "echo app"),
        ],
        ..WorldPlan::default()
    };
    assert!(
        owners(&plan, 0).is_empty(),
        "a failed image build runs no hook: its rootfs never finished"
    );
    assert_eq!(
        owners(&plan, 1),
        ["web", "app"],
        "a failing service runs its image's hooks in declaration order"
    );
    assert_eq!(
        owners(&plan, 2),
        ["web", "other", "app"],
        "a failing resource belongs to no image, so every hook runs"
    );
    assert_eq!(owners(&plan, 3), ["other"]);
    assert_eq!(
        owners(&plan, 99),
        ["web", "other", "app"],
        "an unknown step runs every hook"
    );
}
