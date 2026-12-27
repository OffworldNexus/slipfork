//! The failure verdict: the failing step's `✗` row, and the remedy envelope with the fork's owner
//! hint spliced in before its `next:` line.

use serde_json::Value;

use crate::ui::report::{FailureFacts, Palette};

use super::{Action, Narrative};

impl Narrative {
    /// The failure block: the failing step was already streamed line by line, so only its `✗` row
    /// and the remedy envelope are printed here.
    pub(in crate::boot) fn failed(&mut self, event: &Value, palette: Palette) -> Vec<Action> {
        let mut actions = Vec::new();
        let target = event["target"].as_str().or_else(|| event["name"].as_str());
        let live = self
            .steps
            .lock()
            .ok()
            .and_then(|mut steps| steps.take_failure(target, self.active.as_ref()));
        let step_less = live.is_none();
        let verb = live.as_ref().map_or_else(
            || match event["kind"].as_str() {
                // No instruction row existed, so the envelope speaks for the image itself.
                Some("image") => "image".to_owned(),
                _ => phase_verb(event["phase"].as_str().unwrap_or("step")),
            },
            |live| live.phase.verb.clone(),
        );
        if let Some(live) = &live {
            actions.push(Action::Print(live.phase.failed_row(palette)));
        }
        let facts = FailureFacts::from_event(event, None);
        let mut hint: Vec<String> = self
            .locks
            .as_ref()
            .and_then(|check| check.hint(&self.locked))
            .map(|(message, next)| vec![format!("  {message}"), format!("  next: {next}")])
            .unwrap_or_default();
        self.locked.clear();
        for row in facts.boot_lines(
            &verb,
            event["runtime"].as_str(),
            step_less,
            self.verbose,
            palette,
        ) {
            // The owner's line sits between the verdict and the `next:` remedy, as `02` §5 shows.
            if !hint.is_empty() && crate::ui::strip(&row).trim_start().starts_with("next:") {
                actions.extend(hint.drain(..).map(Action::Diagnose));
            }
            actions.push(Action::Diagnose(row));
        }
        actions.extend(hint.drain(..).map(Action::Diagnose));
        self.active = None;
        self.last_printed = None;
        // No tally may survive a verdict, so no provisional row can print afterwards, and a
        // replacement run re-earns its own single headers.
        self.images.clear();
        self.headed.clear();
        actions
    }
}

/// The verb a failure envelope prints when no phase row is live: `run` → `RUN`, `copy` → `COPY`.
fn phase_verb(phase: &str) -> String {
    match phase {
        "" => "step".to_owned(),
        other => other.to_ascii_uppercase(),
    }
}
