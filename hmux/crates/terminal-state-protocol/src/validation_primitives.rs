use super::{BufferId, MAX_COLUMNS, MAX_GRID_ROWS, ProtocolError};

pub(crate) fn validate_geometry(columns: u32, rows: u32) -> Result<(), ProtocolError> {
    if columns == 0 || columns as usize > MAX_COLUMNS || rows == 0 || rows as usize > MAX_GRID_ROWS
    {
        return Err(ProtocolError::InvalidRecord(
            "terminal geometry is outside caps",
        ));
    }
    Ok(())
}

pub(crate) fn validate_buffer_id(value: i32) -> Result<(), ProtocolError> {
    if value != BufferId::Normal as i32 && value != BufferId::Alternate as i32 {
        return Err(ProtocolError::InvalidRecord("buffer id is invalid"));
    }
    Ok(())
}

pub(crate) fn validate_text(
    value: &str,
    minimum: usize,
    maximum: usize,
    reason: &'static str,
) -> Result<(), ProtocolError> {
    if value.len() < minimum || value.len() > maximum {
        return Err(ProtocolError::InvalidRecord(reason));
    }
    Ok(())
}

pub(crate) fn validate_bytes(
    value: &[u8],
    minimum: usize,
    maximum: usize,
    reason: &'static str,
) -> Result<(), ProtocolError> {
    if value.len() < minimum || value.len() > maximum {
        return Err(ProtocolError::InvalidRecord(reason));
    }
    Ok(())
}
