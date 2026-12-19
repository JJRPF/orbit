//! Linux: a page's copy, cut and paste, through the desktop's clipboard.
//!
//! Off-screen CEF on Linux keeps a clipboard of its own: Chromium has no
//! window on the desktop to own a Wayland selection with, so what a page
//! copies stays inside Chromium and what other apps copy never reaches it.
//! gpui's clipboard is the desktop's, so the page's editing commands go
//! through it instead:
//!
//! - **Copy and cut** ask the focused frame for its selected text. The frame
//!   answers on its console with a number only this request knows
//!   ([`PageClipboard::ask`]), and the pump puts the text on gpui's
//!   clipboard. Copy still runs Chromium's own command too, so the page hears
//!   its `copy` event and the page's own clipboard agrees.
//! - **Paste** hands gpui's clipboard text to the focused frame as a `paste`
//!   event, which editors read, and types it in where nobody took it.

use std::cell::{Cell, RefCell};

/// What a clipboard answer starts with, after [`crate::MESSAGE_PREFIX`].
const TAG: &str = "clipboard:";

/// The copy waiting for its answer, and the text it brought.
#[derive(Default)]
pub(crate) struct PageClipboard {
    pending: Cell<Option<u64>>,
    copied: RefCell<Option<String>>,
}

impl PageClipboard {
    /// Starts a copy: the number its answer has to carry. A copy before it
    /// that has not answered is given up.
    pub(crate) fn ask(&self) -> u64 {
        let nonce = nonce();
        self.pending.set(Some(nonce));
        nonce
    }

    /// A message from the page's console. True when it is a clipboard answer,
    /// which is never passed on: the one asked for is kept for the pump, and
    /// any other is a page making one up, or one too late.
    pub(crate) fn hear(&self, payload: &str) -> bool {
        let Some(rest) = payload.strip_prefix(TAG) else {
            return false;
        };
        let answer = rest
            .split_once(':')
            .and_then(|(nonce, text)| Some((nonce.parse::<u64>().ok()?, text)));
        match (answer, self.pending.get()) {
            (Some((nonce, text)), Some(pending)) if nonce == pending => {
                self.pending.set(None);
                *self.copied.borrow_mut() = Some(text.to_string());
            }
            _ => log::debug!("ignored a clipboard answer nobody asked for"),
        }
        true
    }

    /// The text a copy brought, once.
    pub(crate) fn take_copied(&self) -> Option<String> {
        self.copied.borrow_mut().take()
    }
}

/// A number a page cannot guess.
fn nonce() -> u64 {
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos()),
    );
    hasher.finish()
}

/// The element that has the keyboard, inside shadow roots too.
const FOCUSED: &str = "let el = document.activeElement; \
    while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;";

/// JavaScript for the focused frame: posts the selected text, a password's
/// excepted, and with `cut` deletes it from a field or editable.
///
/// A page that silenced `console.debug` would swallow the answer, so a clean
/// one is taken from a blank frame of its own then.
pub(crate) fn copy_script(nonce: u64, cut: bool) -> String {
    let prefix = format!("{}{TAG}{nonce}:", crate::MESSAGE_PREFIX);
    format!(
        r#"(() => {{
  {FOCUSED}
  let text = '';
  const field = el instanceof HTMLTextAreaElement ||
    (el instanceof HTMLInputElement && el.type !== 'password' && typeof el.selectionStart === 'number');
  if (field) {{
    text = el.value.slice(el.selectionStart, el.selectionEnd);
  }} else if (!(el instanceof HTMLInputElement)) {{
    const root = el && el.getRootNode ? el.getRootNode() : document;
    const selection = root.getSelection ? root.getSelection() : document.getSelection();
    text = selection ? selection.toString() : '';
  }}
  if (!text) return;
  let post = console.debug;
  let blank = null;
  if (!/\[native code\]/.test(Function.prototype.toString.call(post))) {{
    blank = document.createElement('iframe');
    blank.style.display = 'none';
    (document.body || document.documentElement).appendChild(blank);
    post = blank.contentWindow.console.debug;
  }}
  post({prefix:?} + text);
  if (blank) blank.remove();
  if ({cut}) document.execCommand('delete');
}})()"#
    )
}

/// JavaScript for the focused frame that pastes `text`: a `paste` event
/// first, for editors that read it, and typed in if none of them took it.
pub(crate) fn paste_script(text: &str) -> String {
    let text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(() => {{
  const text = {text};
  {FOCUSED}
  const target = el || document.body;
  if (!target) return;
  let data = null;
  try {{ data = new DataTransfer(); data.setData('text/plain', text); }} catch (_) {{}}
  const event = new ClipboardEvent('paste', {{ clipboardData: data, bubbles: true, cancelable: true, composed: true }});
  if (target.dispatchEvent(event)) document.execCommand('insertText', false, text);
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_answer_asked_for_is_kept() {
        let clipboard = PageClipboard::default();
        assert!(!clipboard.hear("something else"));
        assert!(clipboard.hear("clipboard:1:made up"));
        assert_eq!(clipboard.take_copied(), None);

        let nonce = clipboard.ask();
        assert!(clipboard.hear(&format!("clipboard:{}:wrong", nonce.wrapping_add(1))));
        assert_eq!(clipboard.take_copied(), None);
        assert!(clipboard.hear(&format!("clipboard:{nonce}:line one\nline: two")));
        assert_eq!(
            clipboard.take_copied().as_deref(),
            Some("line one\nline: two")
        );
        assert_eq!(clipboard.take_copied(), None);

        // Answered once: the same number again is a page replaying it.
        assert!(clipboard.hear(&format!("clipboard:{nonce}:again")));
        assert_eq!(clipboard.take_copied(), None);
    }

    #[test]
    fn a_new_copy_gives_up_the_last() {
        let clipboard = PageClipboard::default();
        let first = clipboard.ask();
        let second = clipboard.ask();
        assert_ne!(first, second);
        clipboard.hear(&format!("clipboard:{first}:old"));
        assert_eq!(clipboard.take_copied(), None);
    }

    #[test]
    fn pasted_text_is_a_string_in_the_script() {
        let script = paste_script("a\"b\n</script>`${x}`");
        assert!(script.contains(r#"const text = "a\"b\n</script>`${x}`";"#));
    }
}
