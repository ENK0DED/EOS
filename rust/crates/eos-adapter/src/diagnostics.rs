//! What went wrong in a stage without ending it: the log messages of the reference, bounded,
//! with a summary that names no entity for the log of the server.

/// Messages kept of one stage.
const MAX_MESSAGES: usize = 256;

/// Characters kept of one message.
const MAX_TEXT: usize = 4096;

/// The kind of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An entity could not be read, converted, stored or written.
    Entity,
    /// Home Assistant is not reachable; the rest of the stage was skipped.
    Unreachable,
    /// Meters could not be registered as measurement keys.
    Meters,
    /// A measurement key of an older version, or an ambiguous one.
    MeasurementKey,
    /// A configured solution entity without a value in the solution.
    SolutionKey,
    /// An entity could not be published to the MQTT broker.
    Mqtt,
}

impl Kind {
    /// A text without the names of entities, addresses or answers of a service.
    #[must_use]
    pub fn summary(self) -> &'static str {
        match self {
            Self::Entity => "Home Assistant entity update failed",
            Self::Unreachable => {
                "Home Assistant is not reachable: the remaining requests are skipped"
            }
            Self::Meters => "Home Assistant meters cannot be registered",
            Self::MeasurementKey => "Legacy Home Assistant measurement key",
            Self::SolutionKey => {
                "The solution has no value for a configured Home Assistant entity, which is set \
                 to unknown"
            }
            Self::Mqtt => "MQTT publish failed",
        }
    }

    /// Logged as an error by the reference, else as a warning.
    #[must_use]
    pub fn is_error(self) -> bool {
        !matches!(self, Self::MeasurementKey | Self::SolutionKey)
    }
}

/// A message of the latest stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Its kind.
    pub kind: Kind,
    /// The message of the reference. It can name entities and show answers of a service.
    pub message: String,
}

/// The messages of the latest stage.
#[derive(Default)]
pub(crate) struct Diagnostics(Vec<Diagnostic>);

impl Diagnostics {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn add(&mut self, kind: Kind, message: &str) {
        if self.0.len() < MAX_MESSAGES {
            self.0.push(Diagnostic {
                kind,
                message: message.chars().take(MAX_TEXT).collect(),
            });
        }
    }

    pub fn all(&self) -> &[Diagnostic] {
        &self.0
    }
}
