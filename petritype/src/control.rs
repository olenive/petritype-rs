//! Controls: the buttons a net declares, as data a viewer renders and code
//! the net runs.
//!
//! A [`Control`] is a widget of one [`ControlKind`] (a button, a toggle, a
//! slider, a select or a text box) with a name, a label, and a function
//! written beside the net that reads the net and gives the one
//! [`Command`] a press means, or none. [`NetBuilder::control`](crate::NetBuilder::control)
//! declares one, [`Net::controls`] lists them in declaration order, and
//! [`Net::press`] checks the [`Value`] the widget gave against the kind,
//! asks the function, and applies its command whole or refuses it whole.
//! Every effect of a press is an ordinary [`Event`](crate::Event), so a
//! viewer or a runner that follows the log needs nothing new to show it.
//!
//! The rest of a control is for the viewer only: the [`Node`] it acts on,
//! which a legend lights on hover, and the [`Action`] that says what kind of
//! thing a press does, which decides when the viewer draws the control lit.
//! The core stores and runs controls and interprets neither: a viewer never
//! executes a control, it asks the net to.
//!
//! ```
//! use petritype::control::{Control, Pressed, Value};
//! use petritype::{Command, Lent, NetBuilder, NetError, PressError, TakeArc};
//!
//! let mut b = NetBuilder::new();
//! let inbox = b.place::<u32>("Inbox");
//! let out = b.place::<u32>("Out");
//! let double = b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,)).id();
//! b.control(Control::inject("add", "+ 21", inbox, |_, _| 21));
//! b.control(Control::fire("double", "Double", double));
//! // Its own function: empties the inbox, or does nothing when it is empty.
//! b.control(Control::button("clear", "Clear", move |_, net| {
//!     Ok((net.count(inbox.id()) > 0).then(|| Command::set_tokens(inbox, [])))
//! }));
//! let mut net = b.build()?;
//!
//! let names: Vec<&str> = net.controls().iter().map(|c| c.name()).collect();
//! assert_eq!(names, ["add", "double", "clear"]);
//!
//! // A press of a fire control is a fire of its transition.
//! assert!(matches!(
//!     net.press("double", Value::None),
//!     Err(PressError::Fire(NetError::NotEnabled { .. }))
//! ));
//! assert_eq!(net.press("clear", Value::None)?, Pressed::Nothing("clear has nothing to do".into()));
//! assert_eq!(net.press("add", Value::None)?, Pressed::Applied);
//! let Pressed::Fired(firing) = net.press("double", Value::None)? else {
//!     panic!("Double fires");
//! };
//! net.wait(&[firing])?;
//! let (token, _) = net.tokens(out.id()).next().unwrap();
//! assert_eq!(net.token::<u32>(out.id(), token), Some(&42));
//!
//! assert!(matches!(net.press("nope", Value::None), Err(PressError::UnknownControl { .. })));
//! assert!(matches!(net.press("add", Value::Bool(true)), Err(PressError::WrongKind { .. })));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::cmp::Ordering;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;

use crate::command::Command;
use crate::error::{ControlError, PressError};
use crate::ids::{PlaceId, PlaceRef, TransitionId, foreign_place};
use crate::keys::compare_whole;
use crate::net::Net;

/// The widget a control is, and so the [`Value`] a press of it carries.
///
/// The protocol's `kind` (PROTOCOL.md §5.1), with each kind's settings,
/// which the protocol carries in `config`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ControlKind {
    /// A button: a press carries [`Value::None`].
    Button,
    /// An on/off switch: a press carries [`Value::Bool`], the new state.
    Toggle,
    /// A number between `start` and `stop`, both included, in steps of
    /// `step`: a press carries [`Value::Number`]. The step is the widget's;
    /// the net checks only the bounds. A control of this kind has finite
    /// numbers, `start <= stop` and `step > 0` ([`ControlError`]).
    Slider {
        /// The smallest value.
        start: f64,
        /// The largest value.
        stop: f64,
        /// The widget's increment.
        step: f64,
    },
    /// One of `options`: a press carries [`Value::Text`], one of them. A
    /// control of this kind has at least one ([`ControlError`]).
    Select {
        /// The choices, in the order shown.
        options: Vec<String>,
    },
    /// Free text: a press carries [`Value::Text`], possibly empty.
    Text {
        /// The hint shown while the box is empty.
        placeholder: Option<String>,
    },
}

impl ControlKind {
    /// The kind's name on the wire: `"button"`, `"toggle"`, `"slider"`,
    /// `"select"` or `"text"`.
    pub fn name(&self) -> &'static str {
        match self {
            ControlKind::Button => "button",
            ControlKind::Toggle => "toggle",
            ControlKind::Slider { .. } => "slider",
            ControlKind::Select { .. } => "select",
            ControlKind::Text { .. } => "text",
        }
    }

    /// Every reason no control can be of this kind, if none can: a slider whose
    /// numbers are not finite, whose `start` is above its `stop` or whose
    /// `step` is not above zero, and a select with no option.
    fn problems(&self) -> Vec<String> {
        match self {
            ControlKind::Slider { start, stop, step } => {
                let numbers = [("start", start), ("stop", stop), ("step", step)];
                let mut found: Vec<String> = (numbers.iter())
                    .filter(|(_, number)| !number.is_finite())
                    .map(|(what, number)| {
                        format!("a slider's {what} is a finite number, not {number}")
                    })
                    .collect();
                if start.is_finite() && stop.is_finite() && start > stop {
                    found.push(format!("a slider's start {start} is above its stop {stop}"));
                }
                if step.is_finite() && *step <= 0.0 {
                    found.push(format!("a slider's step is above zero, not {step}"));
                }
                found
            }
            ControlKind::Select { options } if options.is_empty() => {
                vec!["a select has at least one option".to_owned()]
            }
            _ => Vec::new(),
        }
    }

    /// Whether `value` can be judged by what this kind may carry: not a number by a
    /// range that is none, nor any value by a list of no options.
    fn judges(&self, value: &Value) -> bool {
        match (self, value) {
            (ControlKind::Slider { start, stop, .. }, Value::Number(_) | Value::Whole(_)) => {
                start.is_finite() && stop.is_finite() && start <= stop
            }
            (ControlKind::Select { options }, _) => !options.is_empty(),
            _ => true,
        }
    }

    /// Whether a press of this kind may carry `value`, and if not, why not.
    pub(crate) fn check(&self, value: &Value) -> Result<(), String> {
        match (self, value) {
            (ControlKind::Button, Value::None) => Ok(()),
            (ControlKind::Button, _) => Err("a button takes no value".to_owned()),
            (ControlKind::Toggle, Value::Bool(_)) => Ok(()),
            (ControlKind::Toggle, _) => Err("a toggle takes a boolean".to_owned()),
            (ControlKind::Slider { start, stop, .. }, Value::Number(n)) => {
                if (*start..=*stop).contains(n) {
                    Ok(())
                } else {
                    Err(format!("{n} is outside {start}..{stop}"))
                }
            }
            (ControlKind::Slider { start, stop, .. }, Value::Whole(n)) => {
                let below = compare_whole(*start, *n).is_some_and(Ordering::is_le);
                let above = compare_whole(*stop, *n).is_some_and(Ordering::is_ge);
                if below && above {
                    Ok(())
                } else {
                    Err(format!("{n} is outside {start}..{stop}"))
                }
            }
            (ControlKind::Slider { .. }, _) => Err("a slider takes a number".to_owned()),
            (ControlKind::Select { options }, Value::Text(choice)) => {
                if options.contains(choice) {
                    Ok(())
                } else {
                    Err(format!("{choice:?} is not one of its options"))
                }
            }
            (ControlKind::Select { .. }, _) => Err("a select takes one of its options".to_owned()),
            (ControlKind::Text { .. }, Value::Text(_)) => Ok(()),
            (ControlKind::Text { .. }, _) => Err("a text control takes a string".to_owned()),
        }
    }
}

/// What kind of thing a press does, for the viewer's lighting rule only
/// (PROTOCOL.md §5.1): the net never reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Action {
    /// Puts a token into the control's place; always lit.
    Inject,
    /// Fires the control's transition; lit while it is enabled.
    Fire,
    /// Switches the control's transition on or off; a toggle whose state is
    /// the transition's switch.
    Switch,
    /// Launches the oldest reservation of the control's transition, which
    /// waits for its launch; lit while it has a firing reserved and is
    /// switched on.
    Launch,
    /// Cancels the oldest reservation of the control's transition, which
    /// waits for its launch; lit while it has a firing reserved.
    Cancel,
}

impl Action {
    /// The action's name on the wire: `"inject"`, `"fire"`, `"switch"`,
    /// `"launch"` or `"cancel"`.
    pub fn name(self) -> &'static str {
        match self {
            Action::Inject => "inject",
            Action::Fire => "fire",
            Action::Switch => "switch",
            Action::Launch => "launch",
            Action::Cancel => "cancel",
        }
    }
}

/// What a press carries, by the control's [`ControlKind`]: nothing for a
/// button, a boolean for a toggle, a number for a slider, a string for a
/// select (one of its options) or a text box.
///
/// With the `serde` feature it is `Serialize` and `Deserialize` as the
/// value itself: `null`, a boolean, a number or a string.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged, from = "ValueRead"))]
#[non_exhaustive]
pub enum Value {
    /// A button's press.
    None,
    /// A toggle's new state.
    Bool(bool),
    /// A slider's value, or a number a launch hands. A whole number past 2^53
    /// either side of 0, which an `f64` need not hold, comes as a variant of
    /// its own that holds it exactly.
    Number(f64),
    /// A select's option, or a text box's text.
    Text(String),
    /// A whole number past 2^53 either side of 0, where an `f64` does not
    /// hold every one: as [`whole`](Value::whole) makes it. A nearer one is a
    /// [`Number`](Value::Number). Hidden: its name is not settled.
    #[doc(hidden)]
    Whole(i64),
}

/// A [`Value`] as it is read, a whole number tried before one with a
/// fraction, which would round it.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum ValueRead {
    None,
    Bool(bool),
    Whole(i64),
    Number(f64),
    Text(String),
}

#[cfg(feature = "serde")]
impl From<ValueRead> for Value {
    fn from(read: ValueRead) -> Value {
        match read {
            ValueRead::None => Value::None,
            ValueRead::Bool(on) => Value::Bool(on),
            ValueRead::Whole(number) => Value::whole(number),
            ValueRead::Number(number) => Value::Number(number),
            ValueRead::Text(text) => Value::Text(text),
        }
    }
}

impl Value {
    /// `number` as a value that holds it exactly: a
    /// [`Number`](Value::Number) up to 2^53 either side of 0, where an `f64`
    /// holds every whole number, and past that a value of its own. Hidden:
    /// its name is not settled.
    #[doc(hidden)]
    pub fn whole(number: i64) -> Value {
        const EXACT: u64 = 1 << f64::MANTISSA_DIGITS;
        if number.unsigned_abs() <= EXACT {
            Value::Number(number as f64)
        } else {
            Value::Whole(number)
        }
    }

    /// Whether it is [`Value::None`], a button's press.
    pub fn is_none(&self) -> bool {
        matches!(self, Value::None)
    }
}

/// What a press did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Pressed {
    /// The control's command was applied: a write, a switch or a
    /// parameter change, its events in the net's log.
    Applied,
    /// The control's function gave no command. The reason is always
    /// `<name> has nothing to do`, the control's name.
    Nothing(String),
    /// A [`Command::Fire`] was applied, a [fire control](Control::fire)'s
    /// say: the firing, at launch, as [`Net::fire`](crate::Net::fire)
    /// hands it back. Its transition function runs like any other, and a
    /// failure is its outcome. For a transition that waits for its launch,
    /// the firing is reserved.
    Fired(crate::Firing),
    /// A [`Command::Launch`] was applied, a
    /// [launch control](Control::launch)'s say: the firing, at launch, as
    /// [`Net::launch`](crate::Net::launch) hands it back.
    Launched(crate::Firing),
    /// A [`Command::Cancel`] was applied, a
    /// [cancel control](Control::cancel)'s say: the firing, failed as
    /// cancelled, as [`Net::cancel`](crate::Net::cancel) hands it back.
    Cancelled(crate::Firing),
}

/// The place or transition a control acts on, for the viewer: the legend
/// lights it while the control's row is hovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Node {
    /// A place of the net.
    Place(PlaceId),
    /// A transition of the net.
    Transition(TransitionId),
}

/// What a press asks of a control, handed the value the core has already
/// checked against the control's kind and the net to read: the command to
/// apply, none, or the press's refusal.
type Function = Arc<dyn Fn(Value, &Net) -> Result<Option<Command>, PressError> + Send + Sync>;

/// A control a net declares: a widget, the node it acts on, and the
/// function a press asks for its command. See the [module](self).
///
/// What it is, for a viewer or a runner to read from [`Net::controls`], is
/// read through its accessors; the function is the net's, asked by
/// [`Net::press`]. The constructors cover the kinds
/// ([`button`](Control::button), [`toggle`](Control::toggle),
/// [`slider`](Control::slider), [`select`](Control::select),
/// [`text`](Control::text)) with a function of the author's, and the
/// actions ([`inject`](Control::inject), [`fire`](Control::fire),
/// [`switch`](Control::switch), [`launch`](Control::launch),
/// [`cancel`](Control::cancel)) with one written for them, which give that
/// action's [`Command`]. An author's function is handed the press's
/// [`Value`] and the net, to read, and returns `Ok(Some(command))`,
/// `Ok(None)` for nothing to do, or `Err` with its own words, which
/// [`Net::press`] gives back as [`PressError::Refused`].
///
/// # Checked as it is made
///
/// A control is one a widget can show: a slider's numbers are finite, its
/// `start` is no more than its `stop` and its `step` is above zero; a
/// select has at least one option; and an initial value is one a press of
/// the kind could carry, a slider's within its range and a select's among
/// its options; and a node is given only to a control with no
/// [`Action`], whose node is its action's. The constructors and the
/// `with_` methods that could make one otherwise return a
/// [`ControlError`] instead, which converts
/// into a [`BuildError`](crate::BuildError) for `?` in a function that
/// builds a net. The fields are private, so a control stays as it was
/// checked. Its name is checked with the net's other names, at
/// [`build`](crate::NetBuilder::build): unique, and not empty.
///
/// ```
/// use petritype::control::Control;
///
/// let speed = Control::slider("speed", "Speed", 0.0, 10.0, 0.5, 1.0, |_, _| Ok(None))?;
/// assert_eq!(speed.name(), "speed");
/// let refused = Control::slider("speed", "Speed", 10.0, 0.0, 0.5, 1.0, |_, _| Ok(None));
/// assert_eq!(
///     refused.unwrap_err().to_string(),
///     "control \"speed\": a slider's start 10 is above its stop 0",
/// );
/// # Ok::<(), petritype::ControlError>(())
/// ```
#[derive(Clone)]
pub struct Control {
    name: String,
    label: String,
    kind: ControlKind,
    node: Option<Node>,
    action: Option<Action>,
    initial: Option<Value>,
    function: Function,
}

impl Control {
    /// Unique within the net: what [`Net::press`] names.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What the viewer shows.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The widget, and so the value a press carries.
    pub fn kind(&self) -> &ControlKind {
        &self.kind
    }

    /// The place or transition the control acts on, if it acts on one.
    pub fn node(&self) -> Option<Node> {
        self.node
    }

    /// What kind of thing a press does, if the control says.
    pub fn action(&self) -> Option<Action> {
        self.action
    }

    /// The widget's value before anyone touches it, for the kinds that
    /// have one: a toggle's state, a slider's number, a select's option.
    pub fn initial(&self) -> Option<&Value> {
        self.initial.as_ref()
    }

    /// This control as it is, or every reason no widget can show it: its kind's
    /// [problems](ControlKind::problems), then an initial value a press of
    /// the kind could not carry.
    fn checked(self) -> Result<Control, ControlError> {
        let mut found = self.kind.problems();
        if let Some(initial) = &self.initial
            && self.kind.judges(initial)
            && let Err(reason) = self.kind.check(initial)
        {
            found.push(format!("its initial value cannot be its own: {reason}"));
        }
        if found.is_empty() {
            return Ok(self);
        }
        Err(ControlError {
            control: self.name,
            reason: found.join(crate::error::ALSO),
        })
    }

    /// A control of `kind` with the author's function and nothing else.
    fn new(
        name: impl Into<String>,
        label: impl Into<String>,
        kind: ControlKind,
        initial: Option<Value>,
        f: impl Fn(Value, &Net) -> Result<Option<Command>, String> + Send + Sync + 'static,
    ) -> Control {
        Control {
            name: name.into(),
            label: label.into(),
            kind,
            node: None,
            action: None,
            initial,
            function: Arc::new(move |value, net| f(value, net).map_err(PressError::Refused)),
        }
    }

    /// A control of an action, a button acting on `node`, whose function
    /// is `function`.
    fn of_action(
        name: impl Into<String>,
        label: impl Into<String>,
        node: Node,
        action: Action,
        function: impl Fn(Value, &Net) -> Result<Option<Command>, PressError> + Send + Sync + 'static,
    ) -> Control {
        Control {
            name: name.into(),
            label: label.into(),
            kind: ControlKind::Button,
            node: Some(node),
            action: Some(action),
            initial: None,
            function: Arc::new(function),
        }
    }

    /// A button: `f` is handed [`Value::None`].
    pub fn button(
        name: impl Into<String>,
        label: impl Into<String>,
        f: impl Fn(Value, &Net) -> Result<Option<Command>, String> + Send + Sync + 'static,
    ) -> Control {
        Control::new(name, label, ControlKind::Button, None, f)
    }

    /// A text box, with `placeholder` as its hint while empty: `f` is
    /// handed [`Value::Text`].
    pub fn text(
        name: impl Into<String>,
        label: impl Into<String>,
        placeholder: Option<&str>,
        f: impl Fn(Value, &Net) -> Result<Option<Command>, String> + Send + Sync + 'static,
    ) -> Control {
        let kind = ControlKind::Text {
            placeholder: placeholder.map(str::to_owned),
        };
        Control::new(name, label, kind, None, f)
    }

    /// A toggle, `initial` on or off: `f` is handed [`Value::Bool`], the
    /// new state.
    pub fn toggle(
        name: impl Into<String>,
        label: impl Into<String>,
        initial: bool,
        f: impl Fn(Value, &Net) -> Result<Option<Command>, String> + Send + Sync + 'static,
    ) -> Control {
        Control::new(
            name,
            label,
            ControlKind::Toggle,
            Some(Value::Bool(initial)),
            f,
        )
    }

    /// A slider from `start` to `stop` in steps of `step`, at `initial`: `f`
    /// is handed [`Value::Number`], within the bounds.
    ///
    /// # Errors
    ///
    /// [`ControlError`] for a number that is not finite, a `start` above
    /// `stop`, a `step` that is not above zero, or an `initial` outside
    /// `start..=stop`.
    pub fn slider(
        name: impl Into<String>,
        label: impl Into<String>,
        start: f64,
        stop: f64,
        step: f64,
        initial: f64,
        f: impl Fn(Value, &Net) -> Result<Option<Command>, String> + Send + Sync + 'static,
    ) -> Result<Control, ControlError> {
        let kind = ControlKind::Slider { start, stop, step };
        Control::new(name, label, kind, Some(Value::Number(initial)), f).checked()
    }

    /// A select of `options`, at `initial`: `f` is handed [`Value::Text`],
    /// one of the options.
    ///
    /// # Errors
    ///
    /// [`ControlError`] for no option, or an `initial` that is none of
    /// them.
    pub fn select<S: Into<String>>(
        name: impl Into<String>,
        label: impl Into<String>,
        options: impl IntoIterator<Item = S>,
        initial: impl Into<String>,
        f: impl Fn(Value, &Net) -> Result<Option<Command>, String> + Send + Sync + 'static,
    ) -> Result<Control, ControlError> {
        let kind = ControlKind::Select {
            options: options.into_iter().map(Into::into).collect(),
        };
        Control::new(name, label, kind, Some(Value::Text(initial.into())), f).checked()
    }

    /// Puts `make(value, net)` into `place`, [`Command::put`]: a button by
    /// default, another kind with [`with_kind`](Control::with_kind). Its
    /// node is the place and its action [`Action::Inject`].
    ///
    /// `make` is handed the net as it stands before the token goes in, so
    /// that it can read the marking: to number what it makes from the tokens
    /// there are, say, with no counter of its own (Python's `make(value,
    /// graph)`). One that needs only the value ignores it, `|value, _| ...`.
    ///
    /// ```
    /// use petritype::NetBuilder;
    /// use petritype::control::{Control, ControlKind, Value};
    ///
    /// let mut b = NetBuilder::new();
    /// let queue = b.place::<String>("Queue");
    /// b.control(
    ///     Control::inject("join", "+ Join", queue, move |value, net| match value {
    ///         Value::Text(name) if !name.is_empty() => name,
    ///         _ => format!("Guest {}", net.count(queue.id()) + 1),
    ///     })
    ///     .with_kind(ControlKind::Text { placeholder: Some("name".into()) })?,
    /// );
    /// let mut net = b.build()?;
    ///
    /// for typed in ["", "Ada", ""] {
    ///     net.press("join", Value::Text(typed.into()))?;
    /// }
    /// let names: Vec<&String> = net
    ///     .tokens(queue.id())
    ///     .filter_map(|(token, _)| net.token::<String>(queue.id(), token))
    ///     .collect();
    /// assert_eq!(names, ["Guest 1", "Ada", "Guest 3"]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A press of it on a net that `place` does not belong to is refused,
    /// a [`PressError::Refused`], before `make` is asked; and one whose
    /// token the place refuses, a place at its
    /// [capacity](crate::NetBuilder::capacity) say, is a
    /// [`PressError::Write`] with that refusal: the net unchanged either
    /// way.
    pub fn inject<T: Send + Sync + 'static>(
        name: impl Into<String>,
        label: impl Into<String>,
        place: PlaceRef<T>,
        make: impl Fn(Value, &Net) -> T + Send + Sync + 'static,
    ) -> Control {
        Control::of_action(
            name,
            label,
            Node::Place(place.id()),
            Action::Inject,
            move |value, net| {
                if !net.takes.has(place.net()) {
                    return Err(PressError::Refused(foreign_place(
                        "inject",
                        place.id(),
                        place.net(),
                        net.id(),
                    )));
                }
                Ok(Some(Command::put(place, make(value, net))))
            },
        )
    }

    /// Fires `transition`, [`Command::fire`]: a button, its node the
    /// transition and its action [`Action::Fire`]. A press is a
    /// [`fire`](Net::fire) of it: [`Pressed::Fired`] at launch, and a
    /// transition that cannot launch is refused with the reason,
    /// [`PressError::Fire`], the net untouched; a transition function that
    /// fails is its firing's [`Outcome`](crate::Outcome).
    pub fn fire(
        name: impl Into<String>,
        label: impl Into<String>,
        transition: TransitionId,
    ) -> Control {
        Control::of_action(
            name,
            label,
            Node::Transition(transition),
            Action::Fire,
            move |_, _| Ok(Some(Command::fire(transition))),
        )
    }

    /// Launches the oldest reservation of `transition`, a transition that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch),
    /// [`Command::launch`]: a button, its node the transition and its
    /// action [`Action::Launch`],
    /// which [`with_kind`](Control::with_kind) makes a control of any kind.
    /// A press is a [`launch`](Net::launch) of it with the value the press
    /// carries, a button's none, a toggle's boolean, a slider's number, a
    /// select's or a text box's text: [`Pressed::Launched`] at launch, and
    /// a launch refused is [`PressError::Launch`] with the reason, the
    /// reservation standing. The build refuses one whose transition does
    /// not wait for its launch
    /// ([`BuildError::LaunchControlNode`](crate::BuildError::LaunchControlNode)).
    ///
    /// ```
    /// use petritype::control::{Control, ControlKind, Pressed, Value};
    /// use petritype::{AskFiring, FiringInfo, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<u32>("Orders");
    /// let shipped = b.place::<(u32, f64)>("Shipped");
    /// b.seed(orders, [7]);
    /// let ship = b
    ///     .transition(
    ///         "Ship",
    ///         (TakeArc::new(orders).named("order"), AskFiring),
    ///         (shipped.named("shipped"),),
    ///         |order: Lent<u32>, firing: FiringInfo| {
    ///             let Value::Number(speed) = firing.launch_value() else { unreachable!() };
    ///             ((*order, *speed),)
    ///         },
    ///     )
    ///     .waits_for_launch()
    ///     .id();
    /// let speed = ControlKind::Slider { start: 1.0, stop: 3.0, step: 1.0 };
    /// b.control(Control::launch("ship", "Ship at", ship).with_kind(speed)?);
    /// let mut net = b.build()?;
    ///
    /// net.fire(ship)?;
    /// let Pressed::Launched(firing) = net.press_with("ship", Value::Number(2.0), Launch::WAIT)? else {
    ///     panic!("a launch control launches");
    /// };
    /// assert!(firing.outcome().is_some_and(|outcome| outcome.landed()));
    /// let (token, _) = net.tokens(shipped.id()).next().unwrap();
    /// assert_eq!(net.token(shipped.id(), token), Some(&(7u32, 2.0)));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn launch(
        name: impl Into<String>,
        label: impl Into<String>,
        transition: TransitionId,
    ) -> Control {
        Control::of_action(
            name,
            label,
            Node::Transition(transition),
            Action::Launch,
            move |value, _| Ok(Some(Command::launch(transition, value))),
        )
    }

    /// Cancels the oldest reservation of `transition`, a transition that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch),
    /// [`Command::cancel`]: a button, its node the transition and its
    /// action [`Action::Cancel`],
    /// which [`with_kind`](Control::with_kind) makes a control of any kind,
    /// whose value is checked and not used. A press is a
    /// [`cancel`](Net::cancel) of it, switched on or off:
    /// [`Pressed::Cancelled`] with the firing, failed as cancelled, and a
    /// cancel refused is [`PressError::Cancel`] with the reason. The build
    /// refuses one whose transition does not wait for its launch
    /// ([`BuildError::CancelControlNode`](crate::BuildError::CancelControlNode)).
    ///
    /// ```
    /// use petritype::control::{Control, Pressed, Value};
    /// use petritype::{FailureKind, Lent, NetBuilder, NetError, PressError, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<u32>("Orders");
    /// let shipped = b.place::<u32>("Shipped");
    /// b.seed(orders, [7]);
    /// let ship = b
    ///     .transition("Ship", (TakeArc::new(orders).named("order"),), (shipped.named("shipped"),), |order: Lent<u32>| (*order,))
    ///     .waits_for_launch()
    ///     .id();
    /// b.control(Control::cancel("hold_back", "Hold back", ship));
    /// let mut net = b.build()?;
    ///
    /// net.fire(ship)?;
    /// let Pressed::Cancelled(firing) = net.press("hold_back", Value::None)? else {
    ///     panic!("a cancel control cancels");
    /// };
    /// let failure = firing.outcome().and_then(|outcome| outcome.failure()).expect("failed");
    /// assert_eq!(failure.kind, FailureKind::Cancelled);
    /// assert_eq!(net.count(orders.id()), 1, "the order is back");
    /// assert!(matches!(
    ///     net.press("hold_back", Value::None),
    ///     Err(PressError::Cancel(NetError::NotReserved(_)))
    /// ));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn cancel(
        name: impl Into<String>,
        label: impl Into<String>,
        transition: TransitionId,
    ) -> Control {
        Control::of_action(
            name,
            label,
            Node::Transition(transition),
            Action::Cancel,
            move |_, _| Ok(Some(Command::cancel(transition))),
        )
    }

    /// The transition whose reservations a [launch](Control::launch) or a
    /// [cancel](Control::cancel) control acts on: its node, which its
    /// action fixes.
    pub(crate) fn reservations_of(&self) -> Option<TransitionId> {
        match (self.action, self.node) {
            (Some(Action::Launch | Action::Cancel), Some(Node::Transition(transition))) => {
                Some(transition)
            }
            _ => None,
        }
    }

    /// Switches `transition` on or off, [`Command::switch_on`] or
    /// [`Command::switch_off`]: a toggle, initially on, its node the
    /// transition and its action [`Action::Switch`].
    pub fn switch(
        name: impl Into<String>,
        label: impl Into<String>,
        transition: TransitionId,
    ) -> Control {
        let mut control = Control::toggle(name, label, true, move |value, _| match value {
            Value::Bool(true) => Ok(Some(Command::switch_on(transition))),
            Value::Bool(false) => Ok(Some(Command::switch_off(transition))),
            _ => Err("a switch control takes a boolean".to_owned()),
        });
        control.node = Some(Node::Transition(transition));
        control.action = Some(Action::Switch);
        control
    }

    /// This control with another kind: how an [`inject`](Control::inject)
    /// becomes a text box or a select. The initial value is left as it was.
    ///
    /// # Errors
    ///
    /// [`ControlError`] for a kind no control can be, a slider's or a
    /// select's as [`slider`](Control::slider) and
    /// [`select`](Control::select) refuse them, and for an initial value the
    /// new kind cannot take.
    pub fn with_kind(mut self, kind: ControlKind) -> Result<Control, ControlError> {
        self.kind = kind;
        self.checked()
    }

    /// This control with an initial value.
    ///
    /// # Errors
    ///
    /// [`ControlError`] for a value a press of the control's kind could not
    /// carry: the wrong type, a number outside a slider's range, a select's
    /// option it does not list.
    pub fn with_initial(mut self, initial: Value) -> Result<Control, ControlError> {
        self.initial = Some(initial);
        self.checked()
    }

    /// This control acting on `node`, a place or a transition of its net,
    /// which a viewer lights while the control's row is hovered: for a
    /// control with a function of its own, which names no node unless given
    /// one.
    /// It declares no [`Action`], so a viewer draws it lit at all times. A
    /// second call replaces the node the first gave.
    ///
    /// The node is not checked against the net, as no control's is: a
    /// [`PlaceId`] does not say whose it is.
    ///
    /// ```
    /// use petritype::control::{Action, Control, Node};
    /// use petritype::{Command, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let shelf = b.place::<u32>("Shelf");
    /// let clear = Control::button("clear", "Clear", move |_, _| Ok(Some(Command::set_tokens(shelf, []))))
    ///     .with_node(Node::Place(shelf.id()))?;
    /// assert_eq!((clear.node(), clear.action()), (Some(Node::Place(shelf.id())), None));
    ///
    /// let add = Control::inject("add", "Add", shelf, |_, _| 1);
    /// assert_eq!(add.action(), Some(Action::Inject));
    /// assert_eq!(
    ///     add.with_node(Node::Place(shelf.id())).unwrap_err().to_string(),
    ///     "control \"add\": its node is the one its action, \"inject\", works on, and it takes no other",
    /// );
    /// # Ok::<(), petritype::ControlError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ControlError`] for a control with an [`Action`] (an
    /// [`inject`](Control::inject), [`fire`](Control::fire),
    /// [`launch`](Control::launch), [`cancel`](Control::cancel) or
    /// [`switch`](Control::switch)), whose node is the one its action works
    /// on.
    pub fn with_node(mut self, node: Node) -> Result<Control, ControlError> {
        if let Some(action) = self.action {
            return Err(ControlError {
                control: self.name,
                reason: format!(
                    "its node is the one its action, {:?}, works on, and it takes no other",
                    action.name()
                ),
            });
        }
        self.node = Some(node);
        self.checked()
    }
}

impl fmt::Debug for Control {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Control")
            .field("name", &self.name)
            .field("label", &self.label)
            .field("kind", &self.kind)
            .field("node", &self.node)
            .field("action", &self.action)
            .field("initial", &self.initial)
            .finish_non_exhaustive()
    }
}

impl Net {
    /// The controls the net declares, in declaration order: what a viewer
    /// builds its legend from and a runner serves as `topology.controls`.
    pub fn controls(&self) -> &[Control] {
        &self.controls
    }

    /// Presses the control called `name` with `value`: checks the value
    /// against the control's [`ControlKind`], asks its function for its
    /// [`Command`], and applies the command whole or refuses it whole, as
    /// [`apply`](Net::apply) does, from inside the net.
    ///
    /// A [`Fire`](Command::Fire) returns at launch with the firing,
    /// [`Pressed::Fired`], the transition function running like any other
    /// and a failure its [`Outcome`](crate::Outcome); a
    /// [`Launch`](Command::Launch) and a [`Cancel`](Command::Cancel) return
    /// theirs, [`Pressed::Launched`] and [`Pressed::Cancelled`]; any other
    /// command [`Pressed::Applied`], its effects ordinary
    /// [`Event`](crate::Event)s in the log. A function that gives no
    /// command is [`Pressed::Nothing`], `<name> has nothing to do`.
    ///
    /// The press itself notices nothing of the net's firings: the function
    /// reads the net as it stands, a firing out of time still in flight.
    /// The command notices them as [`apply`](Net::apply) does: a `Fire`, a
    /// `Launch` and a `Cancel` first land what has returned and fail what is
    /// out of time, and any other command notices nothing.
    ///
    /// # Errors
    ///
    /// [`PressError::UnknownControl`] for a name the net does not declare,
    /// [`PressError::WrongKind`] for a value its kind cannot take (an
    /// option it does not list, or a number outside a slider's bounds,
    /// included); [`PressError::Refused`] with the function's words when it
    /// returns `Err`; and for a command refused, the net's refusal under
    /// what the command was ([`PressError::Write`], [`Switch`](PressError::Switch),
    /// [`SetParam`](PressError::SetParam), [`Fire`](PressError::Fire),
    /// [`Launch`](PressError::Launch) or [`Cancel`](PressError::Cancel)),
    /// as [`apply`](Net::apply) refuses it. The net is unchanged in every
    /// case.
    ///
    /// # Encapsulated nets
    ///
    /// A control is inside its net: its command writes any of the net's
    /// places, ports or not, even on an
    /// [encapsulated](Net::is_encapsulated) net, as the net's own
    /// transitions do. No command reaches a net inside a token or a subnet
    /// place but by a port of the subnet.
    ///
    /// # Panics
    ///
    /// If the function panics, before anything is applied, or what the
    /// command runs does, as [`apply`](Net::apply) would: the panic is not
    /// caught here.
    pub fn press(&mut self, name: &str, value: Value) -> Result<Pressed, PressError> {
        self.press_with(name, value, crate::Launch::default())
    }

    /// [`press`](Net::press), a [`Fire`](Command::Fire) or a
    /// [`Launch`](Command::Launch) judged against the thread limit `launch`
    /// states, else the one in force, and, with `launch.wait`, waited for, as
    /// [`apply_with`](Net::apply_with) does. `press` is this with
    /// [`Launch::default()`](crate::Launch).
    ///
    /// # Errors
    ///
    /// As [`press`](Net::press)'s.
    ///
    /// # Panics
    ///
    /// As [`press`](Net::press)'s.
    pub fn press_with(
        &mut self,
        name: &str,
        value: Value,
        launch: crate::Launch,
    ) -> Result<Pressed, PressError> {
        let command = self.press_asked(name, value)?;
        self.press_applied(name, command, launch)
    }

    /// The first moment of [`press_with`](Net::press_with): checks `value`
    /// against the kind of the control called `name` and asks its function
    /// for its command, applying nothing. `None` where it gives none.
    ///
    /// Hidden: for the runner crate, which answers a panic here as the
    /// control's own and a panic in [`press_applied`](Net::press_applied)
    /// as the panic of what its command runs, a fire's or a launch's.
    ///
    /// # Errors
    ///
    /// [`PressError::UnknownControl`], [`PressError::WrongKind`] and
    /// [`PressError::Refused`], as [`press`](Net::press) refuses them.
    ///
    /// # Panics
    ///
    /// If the control's function panics.
    #[doc(hidden)]
    pub fn press_asked(&self, name: &str, value: Value) -> Result<Option<Command>, PressError> {
        let control = self
            .controls
            .iter()
            .find(|control| control.name == name)
            .ok_or_else(|| PressError::UnknownControl {
                name: name.to_owned(),
            })?;
        control
            .kind
            .check(&value)
            .map_err(|reason| PressError::WrongKind {
                control: name.to_owned(),
                reason,
            })?;
        // The function reads the net, and changes nothing of it.
        (control.function)(value, self)
    }

    /// The second moment of [`press_with`](Net::press_with): applies the
    /// `command` the control called `name` gave, from inside the net, as
    /// [`press_with`](Net::press_with) does, `launch` judging a
    /// [`Fire`](Command::Fire) or a [`Launch`](Command::Launch); for no
    /// command, [`Pressed::Nothing`], `<name> has nothing to do`.
    ///
    /// Hidden: for the runner crate, as [`press_asked`](Net::press_asked)
    /// is.
    ///
    /// # Errors
    ///
    /// The net's refusal of the command, under what it was, as
    /// [`press`](Net::press) refuses it.
    ///
    /// # Panics
    ///
    /// If what the command runs does, as [`apply`](Net::apply) would.
    #[doc(hidden)]
    pub fn press_applied(
        &mut self,
        name: &str,
        command: Option<Command>,
        launch: crate::Launch,
    ) -> Result<Pressed, PressError> {
        let Some(command) = command else {
            return Ok(Pressed::Nothing(format!("{name} has nothing to do")));
        };
        let what = What::of(&command);
        // Inside the net while it applies, and outside again however it
        // ends.
        let was_inside = std::mem::replace(&mut self.inside, true);
        let applied = catch_unwind(AssertUnwindSafe(|| self.apply_erased(command, launch)));
        self.inside = was_inside;
        let applied = applied.unwrap_or_else(|payload| resume_unwind(payload));
        match (what, applied) {
            (What::Fire, Ok(Some(firing))) => Ok(Pressed::Fired(firing)),
            (What::Launch, Ok(Some(firing))) => Ok(Pressed::Launched(firing)),
            (What::Cancel, Ok(Some(firing))) => Ok(Pressed::Cancelled(firing)),
            (_, Ok(_)) => Ok(Pressed::Applied),
            (What::Write, Err(error)) => Err(PressError::Write(error)),
            (What::Switch, Err(error)) => Err(PressError::Switch(error)),
            (What::SetParam, Err(error)) => Err(PressError::SetParam(error)),
            (What::Fire, Err(error)) => Err(PressError::Fire(error)),
            (What::Launch, Err(error)) => Err(PressError::Launch(error)),
            (What::Cancel, Err(error)) => Err(PressError::Cancel(error)),
        }
    }
}

/// What a command is, for what a press answers and the variant of its
/// refusal.
#[derive(Clone, Copy)]
enum What {
    Write,
    Switch,
    SetParam,
    Fire,
    Launch,
    Cancel,
}

impl What {
    fn of(command: &Command) -> What {
        match command {
            Command::Extend { .. }
            | Command::SetTokens { .. }
            | Command::Remove { .. }
            | Command::Replace { .. }
            | Command::AddAmount { .. }
            | Command::RemoveAmount { .. }
            | Command::SetAmount { .. } => What::Write,
            Command::SwitchOn { .. } | Command::SwitchOff { .. } => What::Switch,
            Command::SetParam { .. } => What::SetParam,
            Command::Fire { .. } => What::Fire,
            Command::Launch { .. } => What::Launch,
            Command::Cancel { .. } => What::Cancel,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole number is kept exactly: as a `Number` up to 2^53, and past it
    /// apart, also read from JSON, where a number with a fraction or an
    /// exponent stays one.
    #[test]
    fn a_whole_number_is_kept_exactly() {
        let top = 1_i64 << 53;
        for near in [0, 3, -7, top, -top] {
            assert_eq!(Value::whole(near), Value::Number(near as f64));
        }
        for past in [top + 1, top + 2, -top - 1, i64::MAX, i64::MIN] {
            assert_eq!(Value::whole(past), Value::Whole(past));
        }
        #[cfg(feature = "serde")]
        for (text, value) in [
            ("null", Value::None),
            ("true", Value::Bool(true)),
            ("3", Value::Number(3.0)),
            ("2.5", Value::Number(2.5)),
            ("9007199254740992", Value::Number(top as f64)),
            ("9007199254740993", Value::Whole(top + 1)),
            ("-9007199254740993", Value::Whole(-top - 1)),
            ("9223372036854775808", Value::Number(2.0_f64.powi(63))),
            ("1e300", Value::Number(1e300)),
            (
                "\"9007199254740993\"",
                Value::Text("9007199254740993".into()),
            ),
        ] {
            assert_eq!(serde_json::from_str::<Value>(text).unwrap(), value);
            let written = serde_json::to_string(&value).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&written).unwrap(), value);
        }
        #[cfg(feature = "serde")]
        assert_eq!(
            serde_json::to_string(&Value::Whole(top + 1)).unwrap(),
            "9007199254740993"
        );
    }

    #[test]
    fn each_kind_checks_its_value() {
        let slider = ControlKind::Slider {
            start: 0.0,
            stop: 10.0,
            step: 1.0,
        };
        let select = ControlKind::Select {
            options: vec!["a".into(), "b".into()],
        };
        let far = ControlKind::Slider {
            start: 9_007_199_254_740_994.0,
            stop: 1e17,
            step: 1.0,
        };
        let text = ControlKind::Text { placeholder: None };
        let cases = [
            (&ControlKind::Button, Value::None, true),
            (&ControlKind::Button, Value::Text(String::new()), false),
            (&ControlKind::Toggle, Value::Bool(false), true),
            (&ControlKind::Toggle, Value::None, false),
            (&slider, Value::Number(0.0), true),
            (&slider, Value::Number(10.0), true),
            (&slider, Value::Number(10.5), false),
            (&slider, Value::Number(f64::NAN), false),
            (&slider, Value::Whole((1 << 53) + 1), false),
            (&slider, Value::Whole(-(1 << 53) - 1), false),
            (&far, Value::Whole((1 << 53) + 1), false),
            (&far, Value::Whole((1 << 53) + 2), true),
            (&far, Value::Whole((1 << 53) + 3), true),
            (&slider, Value::Text("5".into()), false),
            (&select, Value::Text("b".into()), true),
            (&select, Value::Text("c".into()), false),
            (&select, Value::None, false),
            (&text, Value::Text(String::new()), true),
            (&text, Value::Number(7.0), false),
            (&text, Value::None, false),
        ];
        for (kind, value, ok) in cases {
            assert_eq!(kind.check(&value).is_ok(), ok, "{kind:?} with {value:?}");
        }
    }

    fn noop(_: Value, _: &Net) -> Result<Option<Command>, String> {
        Ok(None)
    }

    fn reason(made: Result<Control, ControlError>) -> String {
        made.expect_err("refused").reason
    }

    /// Python's `ControlSpec.validate`, where the kinds correspond.
    #[test]
    fn a_control_no_widget_can_show_is_refused_as_it_is_made() {
        let slider = |start, stop, step, initial| {
            Control::slider("s", "S", start, stop, step, initial, noop)
        };
        assert!(slider(0.0, 10.0, 0.5, 10.0).is_ok());
        assert!(slider(3.0, 3.0, 1.0, 3.0).is_ok(), "a range of one value");
        assert_eq!(
            reason(slider(f64::NAN, 10.0, 1.0, 1.0)),
            "a slider's start is a finite number, not NaN"
        );
        assert_eq!(
            reason(slider(0.0, f64::INFINITY, 1.0, 1.0)),
            "a slider's stop is a finite number, not inf"
        );
        assert_eq!(
            reason(slider(5.0, 1.0, 1.0, 1.0)),
            "a slider's start 5 is above its stop 1"
        );
        assert_eq!(
            reason(slider(0.0, 1.0, 0.0, 1.0)),
            "a slider's step is above zero, not 0"
        );
        assert_eq!(
            reason(slider(0.0, 1.0, -1.0, 1.0)),
            "a slider's step is above zero, not -1"
        );
        // Every fault is told, but for what follows from another: an initial
        // value outside a range that is none.
        assert_eq!(
            reason(slider(10.0, 0.0, 0.0, 20.0)),
            "a slider's start 10 is above its stop 0; also, a slider's step is above zero, not 0"
        );
        assert_eq!(
            reason(slider(f64::NAN, f64::INFINITY, -1.0, 20.0)),
            "a slider's start is a finite number, not NaN; also, a slider's stop is a finite \
             number, not inf; also, a slider's step is above zero, not -1"
        );
        assert_eq!(
            reason(slider(0.0, 1.0, f64::NAN, 2.0)),
            "a slider's step is a finite number, not NaN; also, its initial value cannot be its \
             own: 2 is outside 0..1"
        );
        let turned = slider(0.0, 1.0, 1.0, 1.0)
            .unwrap()
            .with_kind(ControlKind::Select {
                options: Vec::new(),
            });
        assert_eq!(reason(turned), "a select has at least one option");
        let text = Control::text("ring", "Ring", None, |_, _| Ok(None))
            .with_initial(Value::Text("x".into()))
            .unwrap();
        let kind = ControlKind::Slider {
            start: 10.0,
            stop: 0.0,
            step: 1.0,
        };
        assert_eq!(
            reason(text.with_kind(kind)),
            "a slider's start 10 is above its stop 0; also, its initial value cannot be its own: \
             a slider takes a number"
        );
        assert_eq!(
            reason(slider(0.0, 1.0, 0.5, 2.0)),
            "its initial value cannot be its own: 2 is outside 0..1"
        );
        assert!(reason(slider(0.0, 1.0, 0.5, f64::NAN)).starts_with("its initial value"));

        let select = |options: &[&str], initial| {
            Control::select("m", "M", options.iter().copied(), initial, noop)
        };
        assert!(select(&["a", "b"], "b").is_ok());
        assert_eq!(reason(select(&[], "a")), "a select has at least one option");
        assert_eq!(
            reason(select(&["a", "b"], "c")),
            "its initial value cannot be its own: \"c\" is not one of its options"
        );

        // The `with_` methods are held to the same.
        let button = || Control::button("b", "B", noop);
        assert!(button().with_initial(Value::None).is_ok());
        assert!(
            reason(button().with_initial(Value::Bool(true))).ends_with("a button takes no value")
        );
        let toggle = Control::toggle("t", "T", false, noop);
        assert!(
            reason(toggle.clone().with_initial(Value::Number(1.0)))
                .ends_with("a toggle takes a boolean")
        );
        assert!(
            reason(toggle.with_kind(ControlKind::Text { placeholder: None }))
                .ends_with("a text control takes a string"),
            "a toggle's initial state is no text"
        );
        let text = Control::text("x", "X", Some("hint"), noop);
        assert!(
            text.clone()
                .with_initial(Value::Text(String::new()))
                .is_ok()
        );
        assert_eq!(
            reason(text.with_kind(ControlKind::Select { options: vec![] })),
            "a select has at least one option"
        );
        let inject = button()
            .with_kind(ControlKind::Slider {
                start: 0.0,
                stop: 1.0,
                step: 0.1,
            })
            .expect("no initial value: the widget's own");
        assert!(inject.initial().is_none());
        assert_eq!(
            ControlError {
                control: "s".into(),
                reason: "why".into()
            }
            .to_string(),
            "control \"s\": why"
        );
    }

    #[test]
    fn the_wire_names_are_the_protocol_s() {
        assert_eq!(ControlKind::Button.name(), "button");
        assert_eq!(ControlKind::Text { placeholder: None }.name(), "text");
        assert_eq!(Action::Inject.name(), "inject");
        assert_eq!(Action::Switch.name(), "switch");
        assert_eq!(Action::Launch.name(), "launch");
        assert_eq!(Action::Cancel.name(), "cancel");
    }
}
