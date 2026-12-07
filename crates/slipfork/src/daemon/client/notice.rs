//! The connect-path notices: an ephemeral daemon start, and a stale daemon handed over.

use std::fmt;

/// One notice the connect path shows once per invocation, as a single line on stderr.
///
/// It owns its own colour decision, so a boot renderer never re-renders the hint and the bytes
/// stay identical to the single line the CLI printed before this type existed.
#[derive(Debug, Clone)]
pub enum ConnectNotice {
    /// No packaged daemon answered, so this invocation starts a detached ephemeral one.
    Ephemeral {
        /// Whether ANSI styling is allowed for this invocation (`host.color`).
        color: bool,
    },
    /// An older running daemon was handed over to this CLI's build.
    Upgraded {
        /// The old daemon's version, or `unknown` for one that predates identity.
        from: String,
        /// This CLI's compiled version, now serving.
        to: &'static str,
        /// Whether ANSI styling is allowed for this invocation (`host.color`).
        color: bool,
    },
}

impl ConnectNotice {
    /// The exact bytes the line prints.
    #[must_use]
    pub fn render(&self) -> String {
        match self {
            Self::Ephemeral { color } => {
                crate::ui::report::Palette::new(*color).meta(EPHEMERAL_HINT)
            }
            Self::Upgraded { from, to, color } => crate::ui::report::Palette::new(*color)
                .meta(&format!("upgraded daemon {from} -> {to}")),
        }
    }
}

impl fmt::Display for ConnectNotice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.render())
    }
}

/// The one ephemeral hint; the package enables the user service and the `:80` socket.
const EPHEMERAL_HINT: &str = "• daemon not installed; running ephemeral — \
                              the package enables it; on a tarball run `docs/install.sh`";

#[cfg(test)]
mod tests {
    use super::ConnectNotice;

    #[test]
    fn the_connect_notices_are_one_meta_grey_line_and_colourless_when_off() {
        let upgraded = |color| ConnectNotice::Upgraded {
            from: "0.1.0".to_owned(),
            to: "0.2.0",
            color,
        };
        assert_eq!(
            upgraded(true).render(),
            "\u{1b}[38;5;244mupgraded daemon 0.1.0 -> 0.2.0\u{1b}[0m"
        );
        assert_eq!(upgraded(false).render(), "upgraded daemon 0.1.0 -> 0.2.0");
        assert_eq!(
            ConnectNotice::Ephemeral { color: false }.render(),
            super::EPHEMERAL_HINT
        );
        assert_eq!(
            ConnectNotice::Ephemeral { color: true }.render(),
            format!("\u{1b}[38;5;244m{}\u{1b}[0m", super::EPHEMERAL_HINT)
        );
    }
}
