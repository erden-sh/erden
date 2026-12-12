//! `location.ts`: where a file's bytes sit inside a V1 archive of stored DEFLATE blocks.

use crate::error::{CodecError, ErrorCode};

pub const STORED_BLOCK_HEADER_BYTES: u64 = 5;

/// A file with more runs than this is refused at capture.
pub const MAX_PACKAGE_FILE_LOCATION_RUNS: usize = 2_048;

/// `PackageFileLocation`: the first byte of the file in the archive, and its segments as `(bytes, count)` runs, each
/// segment followed by one block header except the last.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FileLocation {
    pub offset: u64,
    pub runs: Vec<(u64, u64)>,
}

/// `PackageFileSpan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileSpan {
    pub offset: u64,
    pub length: u64,
}

fn invalid_location() -> CodecError {
    CodecError::new(
        ErrorCode::InvalidLocation,
        "Package file location does not describe the archive",
    )
}

/// `PackageFileLocationBuilder`: collects the pieces of one file, in archive order, as the codec reports them.
#[derive(Default)]
pub struct FileLocationBuilder {
    offset: Option<u64>,
    end: u64,
    runs: Vec<(u64, u64)>,
    open: u64,
}

impl FileLocationBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, offset: u64, length: u64) -> Result<(), CodecError> {
        if length == 0 {
            return Ok(());
        }
        if self.offset.is_none() {
            self.offset = Some(offset);
            self.open = length;
            self.end = offset + length;
            return Ok(());
        }
        if offset == self.end {
            self.open += length;
            self.end += length;
            return Ok(());
        }
        if offset <= self.end || !(offset - self.end).is_multiple_of(STORED_BLOCK_HEADER_BYTES) {
            return Err(invalid_location());
        }
        let gap = offset - self.end;
        self.close()?;
        for _ in 1..gap / STORED_BLOCK_HEADER_BYTES {
            self.push(0)?;
        }
        self.open = length;
        self.end = offset + length;
        Ok(())
    }

    fn push(&mut self, bytes: u64) -> Result<(), CodecError> {
        if let Some(last) = self.runs.last_mut()
            && last.0 == bytes
        {
            last.1 += 1;
            return Ok(());
        }
        if self.runs.len() == MAX_PACKAGE_FILE_LOCATION_RUNS {
            return Err(invalid_location());
        }
        self.runs.push((bytes, 1));
        Ok(())
    }

    fn close(&mut self) -> Result<(), CodecError> {
        self.push(self.open)?;
        self.open = 0;
        Ok(())
    }

    pub fn finish(mut self) -> Result<FileLocation, CodecError> {
        let Some(offset) = self.offset else {
            return Ok(FileLocation::default());
        };
        self.close()?;
        Ok(FileLocation {
            offset,
            runs: self.runs,
        })
    }
}

/// `packageFileSpan`: the one contiguous range holding a non-empty file, its block headers included.
pub fn package_file_span(location: &FileLocation) -> FileSpan {
    let mut length = 0;
    let mut segments = 0;
    for (bytes, count) in &location.runs {
        length += bytes * count;
        segments += count;
    }
    FileSpan {
        offset: location.offset,
        length: length + STORED_BLOCK_HEADER_BYTES * segments.saturating_sub(1),
    }
}

/// `decodePackageFileLocation` for an already-typed location: checks it against the file and the archive.
pub fn decode_package_file_location(
    location: &FileLocation,
    byte_size: u64,
    archive_bytes: u64,
) -> Result<FileLocation, CodecError> {
    if location.runs.len() > MAX_PACKAGE_FILE_LOCATION_RUNS
        || (byte_size == 0) != location.runs.is_empty()
        || (byte_size == 0 && location.offset != 0)
    {
        return Err(invalid_location());
    }
    let mut total: u64 = 0;
    let mut previous: Option<u64> = None;
    for (bytes, count) in &location.runs {
        if *count < 1 || previous == Some(*bytes) || *bytes > 0xffff {
            return Err(invalid_location());
        }
        previous = Some(*bytes);
        total = total
            .checked_add(bytes.checked_mul(*count).ok_or_else(invalid_location)?)
            .ok_or_else(invalid_location)?;
    }
    if total != byte_size {
        return Err(invalid_location());
    }
    let span = package_file_span(location);
    if span.offset + span.length > archive_bytes {
        return Err(invalid_location());
    }
    Ok(location.clone())
}

/// `extractPackageFileBytes`: the file's bytes, from a buffer that starts `buffer_offset` bytes into the archive.
pub fn extract_package_file_bytes(
    location: &FileLocation,
    byte_size: u64,
    buffer: &[u8],
    buffer_offset: u64,
) -> Result<Vec<u8>, CodecError> {
    let mut output = Vec::with_capacity(byte_size as usize);
    let mut source = location.offset as i128 - buffer_offset as i128;
    for (bytes, count) in &location.runs {
        for _ in 0..*count {
            if source < 0 || source + *bytes as i128 > buffer.len() as i128 {
                return Err(invalid_location());
            }
            let start = source as usize;
            output.extend_from_slice(&buffer[start..start + *bytes as usize]);
            source += (*bytes + STORED_BLOCK_HEADER_BYTES) as i128;
        }
    }
    Ok(output)
}
