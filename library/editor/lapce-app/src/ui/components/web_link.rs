//! Lapce `web_link` (web_link.rs): link-colored text; a click sends
//! `InternalCommand::OpenWebUri`.

use gpui::{ElementId, Hsla, IntoElement, SharedString, div, prelude::*};

use crate::{command::InternalCommand, listener::Listener};

pub fn web_link(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    uri: impl Into<String>,
    color: Hsla,
    internal_command: Listener<InternalCommand>,
) -> impl IntoElement {
    let uri = uri.into();
    div()
        .id(id)
        .text_color(color)
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            internal_command.send(InternalCommand::OpenWebUri { uri: uri.clone() });
        })
        .child(text.into())
}
