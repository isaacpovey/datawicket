use datawicket_runtime::ConsentId;
use datawicket_ui::ActiveTokens;
use gpui::{AppContext, Context, Focusable, ParentElement, Styled, Subscription, Window, px};
use gpui_component::{
    WindowExt,
    dialog::{DialogEntrance, DialogId},
};

use super::{guide, sheet::ConnectSheet};
use crate::services::Services;

/// Shows the connect sheet above everything in the main window while a program asks.
pub struct MainWindowSheet {
    services: Services,
    shown: Option<(ConsentId, DialogId)>,
    _asking: Subscription,
}

impl MainWindowSheet {
    pub fn new(services: Services, (window, cx): (&mut Window, &mut Context<Self>)) -> Self {
        // The window has no place for a dialog before it is open.
        cx.defer_in(window, |sheet, window, cx| {
            if !sheet.services.guide.read(cx).can_go() {
                guide::show(&sheet.services.guide, (window, cx));
            }
            sheet.follow(window, cx);
            // The small window makes way for this one.
            sheet.services.asking.update(cx, |_, cx| cx.notify());
        });
        Self {
            _asking: cx.observe_in(&services.asking, window, |sheet, _, window, cx| {
                sheet.follow(window, cx);
            }),
            services,
            shown: None,
        }
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.services.asking.read(cx).to_show().cloned();
        let shown = self.shown.map(|(question, _)| question);
        if shown == question.as_ref().map(|it| it.id) {
            return;
        }
        if let Some((_, dialog)) = self.shown.take() {
            window.close_dialog_by_id(dialog, cx);
        }
        let Some(question) = question else {
            return;
        };
        let id = question.id;
        let services = self.services.clone();
        let sheet = cx.new(|cx| ConnectSheet::new((question, services), (window, cx)));
        let keyboard = sheet.focus_handle(cx);
        let dialog = window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .w(px(500.))
                .p_0()
                .bg(cx.tokens().popover)
                .entrance(DialogEntrance::None)
                .close_button(false)
                .overlay_closable(false)
                // The sheet has its own keys, and none of them is Return.
                .keyboard(false)
                .on_ok(|_, _, _| false)
                .on_cancel(|_, _, _| false)
                .child(sheet.clone())
        });
        keyboard.focus(window, cx);
        self.shown = Some((id, dialog));
    }
}
