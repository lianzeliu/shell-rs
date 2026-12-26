use super::{ExplorerId, ExplorerPanel, LocalFolders, TransferJob};
use crate::app::ExplorerDispatch as _;
use crate::{
    app::{ExplorerAction, ExplorerCommand},
    host::ConnectionState,
    i18n::t,
    sftp::{TransferAnswer, TransferChoice, TransferDirection, TransferQuestionKind},
};
use gpui_kit::component::{
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::DialogFooter,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::{cell::Cell, path::PathBuf, rc::Rc};

impl ExplorerPanel {
    /// 上传: straight to the remote directory in front, no confirmation.
    /// A name that is already there still asks (see `open_question`).
    pub(super) fn start_upload(
        &mut self,
        paths: Vec<PathBuf>,
        target: String,
        delete_source: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.connection_state() != ConnectionState::Connected {
            return;
        }
        self.enqueue(
            TransferJob::Upload {
                paths,
                target,
                delete_source,
            },
            window,
            cx,
        );
    }

    /// 下载: straight to `target` — the local directory in front, or the
    /// folder downloads were last sent to — with no confirmation. A name
    /// that is already there still asks (see `open_question`).
    pub(super) fn start_download(
        &mut self,
        paths: Vec<String>,
        target: String,
        delete_source: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.connection_state() != ConnectionState::Connected {
            return;
        }
        let job = TransferJob::Download {
            paths,
            target: target.clone(),
            delete_source,
        };
        // The folder downloads last went to may be gone, or on a drive that is
        // unplugged: fall back to the local side's folder then. Looked at
        // in the background, since a network drive that went away can take
        // long to say so; the queue holds the batch's place either way.
        let local = self.local().read(cx).path();
        if target == local || LocalFolders::current(cx).download.as_ref() != Some(&target) {
            self.enqueue(job, window, cx);
            return;
        }
        let provider = self.local_provider.clone();
        let path = PathBuf::from(&target);
        let found = cx.background_spawn(async move { provider.is_dir(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let target = if found.await { target } else { local };
            let job = match job {
                TransferJob::Download {
                    paths,
                    delete_source,
                    ..
                } => TransferJob::Download {
                    paths,
                    target,
                    delete_source,
                },
                job => job,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.enqueue(job, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn open_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = self.question.clone() else {
            return;
        };
        let form = cx.new(|_| ConflictForm {
            apply_all: false,
            kind: question.kind(),
        });
        let answered = Rc::new(Cell::new(false));
        let sender = self.sender();
        let request_id = question.id();
        let answer = move |choice, all, window: &mut Window, cx: &mut App| {
            let answer = TransferAnswer::new(choice, all);
            sender.send(ExplorerCommand::Answer { request_id, answer }, window, cx);
        };
        let focus = window.focused(cx).unwrap_or_else(|| self.focus_handle(cx));
        self.dialog_open = true;
        self.question_shown = true;
        let upload = self.transfer_direction() == TransferDirection::Upload;
        // Each direction says its own words.
        let either = |upload_text: SharedString, download_text: SharedString| {
            if upload { upload_text } else { download_text }
        };
        let restart_label = either(
            t!("explorer.question.restart_upload"),
            t!("explorer.question.restart_download"),
        );
        let (title, primary_label, primary_choice): (SharedString, SharedString, _) =
            match question.kind() {
                TransferQuestionKind::Conflict => (
                    t!("explorer.question.conflict_title"),
                    t!("explorer.question.overwrite"),
                    TransferChoice::Overwrite,
                ),
                TransferQuestionKind::Resume => (
                    either(
                        t!("explorer.question.resume_upload_title"),
                        t!("explorer.question.resume_download_title"),
                    ),
                    either(
                        t!("explorer.question.resume_upload"),
                        t!("explorer.question.resume_download"),
                    ),
                    TransferChoice::Resume,
                ),
                TransferQuestionKind::InvalidResume => (
                    t!("explorer.question.invalid_resume_title"),
                    restart_label.clone(),
                    TransferChoice::Restart,
                ),
                TransferQuestionKind::Error => (
                    either(
                        t!("explorer.question.upload_failed_title"),
                        t!("explorer.question.download_failed_title"),
                    ),
                    t!("explorer.question.retry"),
                    TransferChoice::Retry,
                ),
            };
        let cancel_label = either(
            t!("explorer.question.cancel_upload"),
            t!("explorer.question.cancel_download"),
        );
        // Enter runs the focused button, never 覆盖 by default: the
        // dialog component binds Enter to its confirm action whatever
        // holds focus, so `on_ok` below is gated on the confirm button
        // actually holding it. Focus elsewhere (the checkbox, the
        // dialog itself) skips this one file.
        let cancel_focus = cx.focus_handle();
        let skip_focus = cx.focus_handle();
        let confirm_focus = cx.focus_handle();
        crate::shared::open_centered_dialog(window, cx, move |dialog, _, _| {
            let answer_button = |id: &'static str,
                                 label: SharedString,
                                 choice: TransferChoice,
                                 focus: &FocusHandle| {
                let (answered, answer, form) = (answered.clone(), answer.clone(), form.clone());
                Button::new(id)
                    .label(label)
                    .track_focus(focus)
                    .on_click(move |_, window, cx| {
                        if !answered.replace(true) {
                            answer(choice, form.read(cx).apply_all, window, cx);
                        }
                        window.close_dialog(cx);
                    })
            };
            dialog
                .title(title.clone())
                .overlay_closable(false)
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().text_sm().child(question.path().to_string()))
                        .child(
                            div()
                                .text_sm()
                                .child(crate::sftp::describe_reason_link(question.message())),
                        )
                        .child(form.clone()),
                )
                .footer(
                    DialogFooter::new()
                        .child(answer_button(
                            "transfer-question-cancel",
                            cancel_label.clone(),
                            TransferChoice::Cancel,
                            &cancel_focus,
                        ))
                        .child(answer_button(
                            "transfer-question-skip",
                            t!("explorer.question.skip"),
                            TransferChoice::Skip,
                            &skip_focus,
                        ))
                        .when(question.kind() == TransferQuestionKind::Resume, |footer| {
                            footer.child(answer_button(
                                "transfer-question-restart",
                                restart_label.clone(),
                                TransferChoice::Restart,
                                &skip_focus,
                            ))
                        })
                        .child(
                            Button::new("transfer-question-confirm")
                                .primary()
                                .label(primary_label.clone())
                                .track_focus(&confirm_focus)
                                .on_click({
                                    let (answered, answer, form) =
                                        (answered.clone(), answer.clone(), form.clone());
                                    move |_, window, cx| {
                                        if !answered.replace(true) {
                                            answer(
                                                primary_choice,
                                                form.read(cx).apply_all,
                                                window,
                                                cx,
                                            );
                                        }
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
                .on_ok({
                    let (answered, answer, form) = (answered.clone(), answer.clone(), form.clone());
                    let (cancel_focus, skip_focus, confirm_focus) = (
                        cancel_focus.clone(),
                        skip_focus.clone(),
                        confirm_focus.clone(),
                    );
                    move |_, window, cx| {
                        if !answered.replace(true) {
                            if confirm_focus.is_focused(window) {
                                answer(primary_choice, form.read(cx).apply_all, window, cx);
                            } else if cancel_focus.is_focused(window) {
                                answer(TransferChoice::Cancel, false, window, cx);
                            } else if skip_focus.is_focused(window) {
                                answer(TransferChoice::Skip, form.read(cx).apply_all, window, cx);
                            } else {
                                answer(TransferChoice::Skip, false, window, cx);
                            }
                        }
                        true
                    }
                })
                .on_close({
                    let (answered, answer, focus) =
                        (answered.clone(), answer.clone(), focus.clone());
                    move |_, window, cx| {
                        if !answered.replace(true) {
                            answer(TransferChoice::Cancel, false, window, cx);
                        }
                        window.focus(&focus, cx);
                    }
                })
        });
    }
}

struct ConflictForm {
    apply_all: bool,
    kind: TransferQuestionKind,
}
impl Render for ConflictForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().when(self.kind == TransferQuestionKind::Conflict, |this| {
            this.child(
                Checkbox::new("transfer-apply-all")
                    .label(t!("explorer.question.apply_to_all"))
                    .checked(self.apply_all)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.apply_all = *value;
                        cx.notify();
                    })),
            )
        })
    }
}
/// Ask before closing an SFTP tab with transfers under way. Confirming goes
/// through the workspace like the tab's other commands.
/// `unsaved` says which files of the tab have changes that closing it
/// would lose, so there is one question, not two.
pub fn confirm_close_transfer(
    explorer: ExplorerId,
    generation: u64,
    direction: TransferDirection,
    unsaved: Option<String>,
    dispatch: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let focus = window.focused(cx);
    let upload = direction == TransferDirection::Upload;
    let either = |upload_text: SharedString, download_text: SharedString| {
        if upload { upload_text } else { download_text }
    };
    let kept = either(
        t!("explorer.close_transfer.upload_kept"),
        t!("explorer.close_transfer.download_kept"),
    );
    let description = match unsaved {
        Some(unsaved) => t!(
            "explorer.close_transfer.two_sentences",
            first = kept,
            second = unsaved
        ),
        None => kept,
    };
    let title = either(
        t!("explorer.close_transfer.upload_title"),
        t!("explorer.close_transfer.download_title"),
    );
    let ok = either(
        t!("explorer.close_transfer.stop_upload"),
        t!("explorer.close_transfer.stop_download"),
    );
    let cancel = either(
        t!("explorer.close_transfer.keep_uploading"),
        t!("explorer.close_transfer.keep_downloading"),
    );
    let restore = move |window: &mut Window, cx: &mut App| {
        if let Some(focus) = &focus {
            window.focus(focus, cx);
        }
    };
    crate::shared::confirm_focused(
        title,
        Some(description),
        ok,
        cancel,
        gpui_kit::component::button::ButtonVariant::Primary,
        Rc::new(move |window, cx| {
            dispatch.dispatch_explorer_action(
                &ExplorerAction::new(explorer, ExplorerCommand::CloseConfirmed)
                    .with_generation(generation),
                window,
                cx,
            );
        }),
        Rc::new(move |window, cx| restore(window, cx)),
        Rc::new(|_, _| {}),
        window,
        cx,
    );
}
