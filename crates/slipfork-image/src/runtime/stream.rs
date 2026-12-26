//! The piped `RUN` child streams: one reader per pipe, feeding one line sink.

use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::Sender;

use super::Stream;

/// One piped child stream, tagged so both readers feed the same line sink.
pub(super) enum Reader {
    Stdout(std::process::ChildStdout),
    Stderr(std::process::ChildStderr),
}

impl Reader {
    pub(super) fn stdout(pipe: std::process::ChildStdout) -> Self {
        Self::Stdout(pipe)
    }

    pub(super) fn stderr(pipe: std::process::ChildStderr) -> Self {
        Self::Stderr(pipe)
    }

    /// The stream this pipe carries.
    fn stream(&self) -> Stream {
        match self {
            Self::Stdout(_) => Stream::Stdout,
            Self::Stderr(_) => Stream::Stderr,
        }
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Stdout(pipe) => pipe.read(buf),
            Self::Stderr(pipe) => pipe.read(buf),
        }
    }
}

pub(super) fn stream_lines(reader: Reader, sender: &Sender<(Stream, String)>) {
    let stream = reader.stream();
    for line in BufReader::new(reader).lines() {
        let Ok(line) = line else { break };
        if sender.send((stream, line)).is_err() {
            break;
        }
    }
}
