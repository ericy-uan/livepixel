//! Where the text caret is. Classic programs tell Windows. Browsers, Electron and most new programs
//! draw their own, and only say where it is to accessibility tools.
use std::{
    sync::mpsc::{channel, Receiver, Sender},
    time::Duration,
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::*,
        Graphics::Gdi::ClientToScreen,
        System::{Com::*, Ole::*, Variant::VARIANT},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
};
/// Another program answers, so it may take long. Typing must not wait for it.
const PATIENCE: Duration = Duration::from_millis(140);

fn sound(r: RECT) -> Option<RECT> {
    // Some programs report an empty box in a corner of the screen when they do not know.
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (h > 3 && h < 400 && w >= 0 && (r.left, r.top) != (0, 0)).then_some(r)
}
unsafe fn classic(g: &GUITHREADINFO) -> Option<RECT> {
    if g.hwndCaret.is_invalid() {
        return None;
    }
    let (mut a, mut b) = (
        POINT {
            x: g.rcCaret.left,
            y: g.rcCaret.top,
        },
        POINT {
            x: g.rcCaret.right,
            y: g.rcCaret.bottom,
        },
    );
    if !ClientToScreen(g.hwndCaret, &mut a).as_bool()
        || !ClientToScreen(g.hwndCaret, &mut b).as_bool()
    {
        return None;
    }
    sound(RECT {
        left: a.x,
        top: a.y,
        right: b.x,
        bottom: b.y,
    })
}
unsafe fn accessible(h: HWND) -> Option<RECT> {
    let mut found = std::ptr::null_mut();
    AccessibleObjectFromWindow(h, OBJID_CARET.0 as u32, &IAccessible::IID, &mut found).ok()?;
    if found.is_null() {
        return None;
    }
    let caret = IAccessible::from_raw(found);
    let (mut x, mut y, mut w, mut t) = (0, 0, 0, 0);
    caret
        .accLocation(&mut x, &mut y, &mut w, &mut t, &VARIANT::from(0i32))
        .ok()?;
    sound(RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + t,
    })
}
unsafe fn boxes(range: &IUIAutomationTextRange) -> Option<RECT> {
    let array = range.GetBoundingRectangles().ok()?;
    if array.is_null() {
        return None;
    }
    let count = SafeArrayGetUBound(array, 1).map_or(0, |n| n + 1);
    let mut v = [0f64; 4];
    if count >= 4 {
        for (i, v) in v.iter_mut().enumerate() {
            let _ = SafeArrayGetElement(array, &(i as i32), v as *mut _ as _);
        }
    }
    let _ = SafeArrayDestroy(array);
    sound(RECT {
        left: v[0] as i32,
        top: v[1] as i32,
        right: (v[0] + v[2]) as i32,
        bottom: (v[1] + v[3]) as i32,
    })
}
unsafe fn automation(uia: &IUIAutomation) -> Option<RECT> {
    let e = uia.GetFocusedElement().ok()?;
    if let Ok(text) = e.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) {
        let mut active = windows::core::BOOL(0);
        if let Ok(range) = text.GetCaretRange(&mut active) {
            if let Some(r) = boxes(&range) {
                return Some(r);
            }
            // An empty range has no box in many programs. Its neighbour does.
            if range
                .MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1)
                .is_ok_and(|n| n != 0)
            {
                if let Some(r) = boxes(&range) {
                    return Some(RECT { left: r.right, ..r });
                }
            }
        }
    }
    if let Ok(text) = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
        if let Some(r) = text
            .GetSelection()
            .and_then(|s| s.GetElement(0))
            .ok()
            .and_then(|range| {
                boxes(&range).or_else(|| {
                    range.ExpandToEnclosingUnit(TextUnit_Character).ok()?;
                    boxes(&range)
                })
            })
        {
            return Some(r);
        }
    }
    // An empty field of one line: its own box will do.
    let r = e.CurrentBoundingRectangle().ok()?;
    (r.bottom - r.top < 90).then_some(r).and_then(sound)
}
/// Is this a field for a password? Its letters must not be read, shown or remembered.
unsafe fn secret(uia: &IUIAutomation) -> bool {
    uia.GetFocusedElement().and_then(|e| e.CurrentIsPassword()).is_ok_and(|p| p.as_bool())
}
/// Where the caret is, and whether a password belongs there.
type Found = (Option<RECT>, bool);
type Ask = (isize, u64);
#[derive(Default)]
pub struct Finder {
    line: Option<(Sender<Ask>, Receiver<(u64, Found)>)>,
    asked: u64,
}
fn worker() -> (Sender<Ask>, Receiver<(u64, Found)>) {
    let (tx, asks) = channel::<Ask>();
    let (answers, rx) = channel();
    std::thread::spawn(move || unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        let uia: Option<IUIAutomation> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
        while let Ok(mut ask) = asks.recv() {
            while let Ok(newer) = asks.try_recv() {
                ask = newer
            }
            let secret = uia.as_ref().is_some_and(|u| secret(u));
            let found = accessible(HWND(ask.0 as _)).or_else(|| uia.as_ref().filter(|_| !secret).and_then(|u| automation(u)));
            if answers.send((ask.1, (found, secret))).is_err() {
                break;
            }
        }
    });
    (tx, rx)
}
impl Finder {
    /// The caret in desktop pixels, and whether this is a field for a password.
    pub unsafe fn find(&mut self, g: &GUITHREADINFO) -> Found {
        let own = classic(g);
        self.asked += 1;
        let (tx, rx) = self.line.get_or_insert_with(worker);
        if tx.send((g.hwndFocus.0 as isize, self.asked)).is_err() {
            self.line = None;
            return (own, false);
        }
        let since = std::time::Instant::now();
        // Late answers to earlier questions come first.
        while let Ok((n, found)) = rx.recv_timeout(PATIENCE.saturating_sub(since.elapsed())) {
            if n == self.asked {
                return (own.or(found.0), found.1);
            }
        }
        (own, false)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonsense_is_not_a_caret() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        assert!(sound(r(0, 0, 0, 20)).is_none());
        assert!(sound(r(300, 200, 300, 200)).is_none());
        assert!(sound(r(300, 200, 301, 218)).is_some());
        assert!(sound(r(-900, 200, -899, 218)).is_some(), "a screen to the left");
    }
}
