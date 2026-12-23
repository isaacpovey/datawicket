mod button;
mod connection_label;
mod empty_state;
mod error_state;
mod key_value_list;
mod picker_chip;
mod pill;
mod segmented_control;
mod shortcut;
mod status_row;
mod tab;

use gpui::{App, ClickEvent, Window};

pub use button::{Availability, Button, ButtonKind};
pub use connection_label::{ConnectionFace, ConnectionLabel, EnvironmentTag};
pub use empty_state::EmptyState;
pub use error_state::{ErrorState, Severity};
pub use key_value_list::KeyValueList;
pub use picker_chip::PickerChip;
pub use pill::{Pill, Tone};
pub use segmented_control::{EffectControl, SegmentedControl};
pub use shortcut::shortcut_text;
pub use status_row::{Progress, StatusRow};
pub use tab::{Selection, Tab};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
