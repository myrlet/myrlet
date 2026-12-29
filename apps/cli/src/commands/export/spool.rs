//! Temporary disk spooling for deferred export sections.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::CliError;

/// A private temporary file holding one deferred section without retaining it in memory.
pub(super) struct Spool {
    file: tempfile::NamedTempFile,
    record_lengths: Vec<u64>,
}

impl Spool {
    /// Create the spool beside the destination so large exports do not consume the system
    /// temporary directory.
    pub(super) fn beside(parent: &Path) -> Result<Self, CliError> {
        let file = tempfile::Builder::new()
            .prefix(".myrlet-export-")
            .tempfile_in(parent)
            .map_err(|error| {
                CliError::Runtime(format!(
                    "failed to create an export temporary file: {error}"
                ))
            })?;
        Ok(Self {
            file,
            record_lengths: Vec::new(),
        })
    }

    /// Append one complete record that `copy_reversed` can replay on its own.
    pub(super) fn push(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.as_file_mut().write_all(bytes)?;
        self.record_lengths.push(bytes.len() as u64);
        Ok(())
    }

    pub(super) fn record_count(&self) -> usize {
        self.record_lengths.len()
    }

    pub(super) fn copy_forward(&mut self, out: &mut impl Write) -> io::Result<()> {
        let file = self.file.as_file_mut();
        file.flush()?;
        file.seek(SeekFrom::Start(0))?;
        io::copy(file, out)?;
        Ok(())
    }

    pub(super) fn copy_reversed(&mut self, out: &mut impl Write) -> io::Result<()> {
        let file = self.file.as_file_mut();
        file.flush()?;
        let mut end = file.seek(SeekFrom::End(0))?;
        for &length in self.record_lengths.iter().rev() {
            let start = end.checked_sub(length).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "export spool length overflow")
            })?;
            file.seek(SeekFrom::Start(start))?;
            let mut record = (&mut *file).take(length);
            io::copy(&mut record, out)?;
            end = start;
        }
        Ok(())
    }
}

impl Write for Spool {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.as_file_mut().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_file_mut().flush()
    }
}
