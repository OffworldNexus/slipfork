//! The plain-text notes one daemon request streams: the adoption or re-home line, and the converge
//! lines of the latest pass. Each is emitted once, by the request that set it.

use super::Core;

impl Core {
    /// Records one adoption line for the request that runs now; a second line in the same request
    /// is appended, so neither a re-home nor an adoption is lost.
    pub(crate) fn note_adoption(&mut self, note: String) {
        self.adoption_note = Some(match self.adoption_note.take() {
            Some(earlier) => format!("{earlier}\n{note}"),
            None => note,
        });
    }

    /// Records one converge line for the verb that runs next; a line repeated by a later round is
    /// kept once.
    pub(crate) fn note_converge(&mut self, note: String) {
        if !self.converge_notes.contains(&note) {
            self.converge_notes.push(note);
        }
    }

    /// Discards the converge lines of an earlier pass, so each verb reports only its own pass.
    pub(crate) fn drop_converge_notes(&mut self) {
        self.converge_notes.clear();
    }

    /// Takes the one plain-text note this request streams, so it is emitted exactly once: the
    /// adoption line, then every converge line the latest pass reported.
    pub(crate) fn take_adoption_note(&mut self) -> Option<String> {
        let mut lines: Vec<String> = self.adoption_note.take().into_iter().collect();
        lines.append(&mut self.converge_notes);
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Discards any adoption line a previous request left undrained (`restart`, `fork`).
    pub(crate) fn drop_adoption_note(&mut self) {
        self.adoption_note = None;
    }
}
