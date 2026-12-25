use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    WithWindow,
    /// No window, only the menu bar icon. Used by launch at login.
    InBackground,
    /// The component gallery, for people working on the UI. Only in debug builds.
    Gallery,
}

impl Launch {
    pub fn from_arguments(arguments: impl IntoIterator<Item = String>) -> Result<Self, AppError> {
        arguments
            .into_iter()
            .try_fold(Self::WithWindow, |_, argument| match argument.as_str() {
                "--background" => Ok(Self::InBackground),
                "--gallery" if cfg!(debug_assertions) => Ok(Self::Gallery),
                _ => Err(AppError::UnknownOption(argument)),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(arguments: &[&str]) -> Result<Launch, AppError> {
        Launch::from_arguments(arguments.iter().map(ToString::to_string))
    }

    #[test]
    fn reads_the_options() {
        assert_eq!(launch(&[]).unwrap(), Launch::WithWindow);
        assert_eq!(launch(&["--background"]).unwrap(), Launch::InBackground);
        assert_eq!(launch(&["--gallery"]).is_ok(), cfg!(debug_assertions));
    }

    #[test]
    fn refuses_an_option_it_does_not_know() {
        assert!(matches!(
            launch(&["--backgruond"]),
            Err(AppError::UnknownOption(option)) if option == "--backgruond"
        ));
    }
}
