//! The single `on <expr>` feature gate.
//!
//! Every walker that traverses declarations (`boot_plan`, world planning, env evaluation)
//! descends through [`each_enabled`], so [`FeatureSet::matches`] runs exactly once per `on`
//! node and no downstream caller re-inspects `on` structure.

use crate::ast::{
    ActiveBody, CommandItem, EnvItem, Hook, HookBody, ImageItem, On, ServiceItem, TopItem,
};
use crate::eval::FeatureSet;
use crate::expr::Command;
use crate::resources::{PostgresItem, S3Item, ValkeyItem};

/// An AST item enum that can be guarded by an `on <expr>` node.
pub trait GatedItem: Sized {
    /// The `on` node carrying this item, when the item is one.
    fn gated(&self) -> Option<&On<Self>>;
}

macro_rules! gated_items {
    ($($item:ty),* $(,)?) => {
        $(
            impl GatedItem for $item {
                fn gated(&self) -> Option<&On<Self>> {
                    match self {
                        Self::On(on) => Some(on),
                        _ => None,
                    }
                }
            }
        )*
    };
}

gated_items!(
    TopItem,
    ImageItem,
    EnvItem,
    ServiceItem,
    PostgresItem,
    ValkeyItem,
    S3Item,
    CommandItem
);

/// Visits every item, descending into `on` bodies the feature set enables.
///
/// Items behind a disabled condition are never yielded, so callers see one already-gated
/// document view and must not match `On` themselves.
pub fn each_enabled<'a, I: GatedItem>(
    items: &'a [I],
    features: &FeatureSet,
    visit: &mut impl FnMut(&'a I),
) {
    for item in items {
        match item.gated() {
            Some(on) => {
                let mut matches = |expr: &crate::expr::Expr| features.matches(expr);
                if let Some(body) = on.active_body(&mut matches) {
                    match body {
                        ActiveBody::Inline(inner) => {
                            each_enabled(std::slice::from_ref(inner), features, visit);
                        }
                        ActiveBody::Block(block) => {
                            each_enabled(&block.items, features, visit);
                        }
                    }
                }
            }
            None => visit(item),
        }
    }
}

/// Visits every declaration under `items` in declaration order, descending through every `on` branch
/// whichever feature set selects it. The static counterpart of [`each_enabled`]: a check that must
/// hold whatever the features are walks here, and never matches `On` itself.
pub(crate) fn each_declared<'a, I: GatedItem>(items: &'a [I], visit: &mut impl FnMut(&'a I)) {
    for item in items {
        match item.gated() {
            Some(on) => on.for_each_branch(&mut |body| match body {
                crate::ast::OnBody::Inline(inner) => {
                    each_declared(std::slice::from_ref(&**inner), visit);
                }
                crate::ast::OnBody::Block(block) => each_declared(block.items.as_slice(), visit),
            }),
            None => visit(item),
        }
    }
}

/// Every command declared under an image's body, in declaration order, through every `on` branch:
/// the hooks of the image and of each of its services, and every command line of a block hook.
pub(crate) fn declared_commands(items: &[ImageItem]) -> Vec<&Command> {
    let mut commands = Vec::new();
    each_declared(items, &mut |item| match item {
        ImageItem::BeforeStart(hook)
        | ImageItem::PreDeploy(hook)
        | ImageItem::PostDeploy(hook)
        | ImageItem::FailedDeploy(hook) => push_hook(hook, &mut commands),
        ImageItem::Service(service) => {
            each_declared(service.body.items.as_slice(), &mut |service_item| {
                if let ServiceItem::BeforeStart(hook)
                | ServiceItem::PreDeploy(hook)
                | ServiceItem::PostDeploy(hook)
                | ServiceItem::FailedDeploy(hook)
                | ServiceItem::Run(hook) = service_item
                {
                    push_hook(hook, &mut commands);
                }
            });
        }
        _ => {}
    });
    commands
}

/// Pushes one hook's commands: its inline command, or every command line of its block.
fn push_hook<'a>(hook: &'a Hook, commands: &mut Vec<&'a Command>) {
    match &hook.body {
        HookBody::Inline(command) => commands.push(command),
        HookBody::Block(block) => each_declared(block.items.as_slice(), &mut |item| {
            if let CommandItem::Command(command) = item {
                commands.push(command);
            }
        }),
    }
}

impl Hook {
    /// The active commands in declaration order; nested `on` branches flatten recursively.
    ///
    /// Boot planning and runtime execution both read this, so the DAG and the pod agree.
    #[must_use]
    pub fn commands(&self, features: &FeatureSet) -> Vec<&Command> {
        match &self.body {
            HookBody::Inline(command) => vec![command],
            HookBody::Block(block) => {
                let mut commands = Vec::new();
                each_enabled(&block.items, features, &mut |item| {
                    if let CommandItem::Command(command) = item {
                        commands.push(command);
                    }
                });
                commands
            }
        }
    }
}
