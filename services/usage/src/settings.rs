//! cc-switch reloads its settings file when a test changes the home directory. AuthBaton's usage
//! code reads no settings, so there is nothing to reload.

#[cfg(test)]
pub(crate) fn reload_settings() -> Result<(), crate::error::AppError> {
    Ok(())
}
