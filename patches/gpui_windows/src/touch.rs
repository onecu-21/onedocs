//! onedocs 터치: 터치스크린의 `WM_POINTER` 메시지를 GPUI의 터치 입력으로 바꾼다.
//!
//! GPUI 본체에는 손가락 하나의 탭, 끌기(스크롤과 관성), 길게 누르기를 알아보는 인식기가 있지만
//! Windows 쪽이 터치를 넘겨주지 않아, 터치스크린은 Windows가 만들어 주는 마우스 입력으로만
//! 동작했다(끌면 스크롤이 아니라 글자 선택이 되고, 핀치는 없었다).
//!
//! - 손가락 하나: `PlatformInput::Touch`로 넘긴다. 탭, 스크롤, 길게 누르기는 GPUI가 알아본다.
//! - 손가락 둘: GPUI 인식기가 아직 핀치를 알아보지 못하므로 여기서 거리 변화를
//!   `PlatformInput::Pinch`로 바꾼다. 이때 이미 시작한 한 손가락 입력은 취소한다.
//! - 이 메시지를 처리했다고 돌려주면 Windows는 같은 터치로 마우스 메시지를 만들지 않는다.
//! - 정밀 터치패드(`PT_TOUCHPAD`)와 펜은 건드리지 않는다.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use gpui::{
    Modifiers, PinchEvent, PlatformInput, Point, TouchEvent, TouchId, TouchPhase, point, px,
};
use windows::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ScreenToClient,
    UI::Input::Pointer::{GetPointerInfo, GetPointerType, POINTER_INFO},
    UI::WindowsAndMessaging::{PT_TOUCH, POINTER_INPUT_TYPE},
};

struct Contact {
    id: TouchId,
    /// 창 안의 위치 (물리 픽셀).
    at: (f32, f32),
    /// 핀치에 쓰였거나 취소되어, 더는 한 손가락 입력으로 넘기지 않는다.
    consumed: bool,
}

/// 핀치 중인 두 손가락(포인터 번호)과 둘 사이의 직전 거리.
#[derive(Clone, Copy)]
struct Pinch {
    fingers: [u32; 2],
    gap: f32,
}

fn middle(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    ((a.0 + b.0) / 2., (a.1 + b.1) / 2.)
}

#[derive(Default)]
pub(crate) struct TouchState {
    next_id: Cell<u64>,
    contacts: RefCell<HashMap<u32, Contact>>,
    pinch: Cell<Option<Pinch>>,
}

pub(crate) enum Pointer {
    Down,
    Update,
    Up,
    /// 시스템이 터치를 가져가 더는 오지 않는다.
    Lost,
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl TouchState {
    /// 포인터가 터치스크린의 것이면 창 안의 위치를 돌려준다.
    pub(crate) fn locate(hwnd: HWND, pointer: u32) -> Option<(f32, f32)> {
        let mut kind = POINTER_INPUT_TYPE::default();
        // SAFETY: 포인터 번호는 메시지가 준 것이고 출력 인자는 이 함수의 지역 변수다.
        unsafe {
            GetPointerType(pointer, &mut kind).ok()?;
            if kind != PT_TOUCH {
                return None;
            }
            let mut info = POINTER_INFO::default();
            GetPointerInfo(pointer, &mut info).ok()?;
            let mut at = POINT {
                x: info.ptPixelLocation.x,
                y: info.ptPixelLocation.y,
            };
            ScreenToClient(hwnd, &mut at).ok().ok()?;
            Some((at.x as f32, at.y as f32))
        }
    }

    pub(crate) fn knows(&self, pointer: u32) -> bool {
        self.contacts.borrow().contains_key(&pointer)
    }

    /// 포인터 하나의 변화를 GPUI 입력들로 바꾼다. `scale`은 창의 배율.
    pub(crate) fn handle(
        &self,
        pointer: u32,
        change: Pointer,
        at: Option<(f32, f32)>,
        scale: f32,
    ) -> Vec<PlatformInput> {
        let logical = |(x, y): (f32, f32)| -> Point<gpui::Pixels> { point(px(x / scale), px(y / scale)) };
        let touch = |id: TouchId, phase: TouchPhase, at: (f32, f32)| {
            PlatformInput::Touch(TouchEvent {
                id,
                phase,
                position: logical(at),
                ..Default::default()
            })
        };
        let pinch = |phase: TouchPhase, delta: f32, center: (f32, f32)| {
            PlatformInput::Pinch(PinchEvent {
                position: logical(center),
                delta,
                modifiers: Modifiers::default(),
                phase,
            })
        };
        let mut out = Vec::new();
        let mut contacts = self.contacts.borrow_mut();

        match change {
            Pointer::Down => {
                let Some(at) = at else { return out };
                self.next_id.set(self.next_id.get() + 1);
                let id = TouchId(self.next_id.get());
                // 셋째 손가락부터는 무시한다.
                let ignored = contacts.len() >= 2;
                contacts.insert(
                    pointer,
                    Contact {
                        id,
                        at,
                        consumed: ignored,
                    },
                );
                if ignored {
                    return out;
                }
                if contacts.len() == 2 {
                    // 한 손가락 입력을 취소하고 핀치를 시작한다.
                    let mut pair = Vec::new();
                    for (&key, contact) in contacts.iter_mut() {
                        if !contact.consumed && contact.id != id {
                            out.push(touch(contact.id, TouchPhase::Cancelled, contact.at));
                        }
                        contact.consumed = true;
                        pair.push((key, contact.at));
                    }
                    let gap = distance(pair[0].1, pair[1].1).max(1.);
                    self.pinch.set(Some(Pinch {
                        fingers: [pair[0].0, pair[1].0],
                        gap,
                    }));
                    out.push(pinch(TouchPhase::Started, 0., middle(pair[0].1, pair[1].1)));
                } else {
                    out.push(touch(id, TouchPhase::Started, at));
                }
            }
            Pointer::Update => {
                let Some(at) = at else { return out };
                let Some(contact) = contacts.get_mut(&pointer) else {
                    return out;
                };
                contact.at = at;
                let (id, consumed) = (contact.id, contact.consumed);
                if let Some(current) = self.pinch.get() {
                    // 핀치를 시작한 두 손가락의 움직임만 본다.
                    if current.fingers.contains(&pointer)
                        && let [Some(a), Some(b)] = current.fingers.map(|f| contacts.get(&f))
                    {
                        let gap = distance(a.at, b.at).max(1.);
                        self.pinch.set(Some(Pinch { gap, ..current }));
                        out.push(pinch(
                            TouchPhase::Moved,
                            gap / current.gap - 1.,
                            middle(a.at, b.at),
                        ));
                    }
                } else if !consumed {
                    out.push(touch(id, TouchPhase::Moved, at));
                }
            }
            Pointer::Up | Pointer::Lost => {
                let Some(contact) = contacts.remove(&pointer) else {
                    return out;
                };
                let phase = if matches!(change, Pointer::Up) {
                    TouchPhase::Ended
                } else {
                    TouchPhase::Cancelled
                };
                if let Some(current) = self.pinch.get() {
                    // 핀치를 시작한 손가락이 떨어지면 핀치가 끝난다. 남은 손가락은 뗄 때까지 무시한다.
                    if current.fingers.contains(&pointer) {
                        self.pinch.set(None);
                        out.push(pinch(TouchPhase::Ended, 0., contact.at));
                    }
                } else if !contact.consumed {
                    out.push(touch(contact.id, phase, contact.at));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(inputs: &[PlatformInput]) -> Vec<String> {
        inputs
            .iter()
            .map(|input| match input {
                PlatformInput::Touch(t) => format!("touch {:?} #{}", t.phase, t.id.0),
                PlatformInput::Pinch(p) => format!("pinch {:?} {:.2}", p.phase, p.delta),
                _ => "other".into(),
            })
            .collect()
    }

    #[test]
    fn one_finger_is_a_touch() {
        let state = TouchState::default();
        let down = state.handle(1, Pointer::Down, Some((10., 10.)), 1.);
        let moved = state.handle(1, Pointer::Update, Some((20., 10.)), 1.);
        let up = state.handle(1, Pointer::Up, None, 1.);
        assert_eq!(kinds(&down), ["touch Started #1"]);
        assert_eq!(kinds(&moved), ["touch Moved #1"]);
        assert_eq!(kinds(&up), ["touch Ended #1"]);
    }

    #[test]
    fn two_fingers_pinch_and_cancel_the_first_touch() {
        let state = TouchState::default();
        state.handle(1, Pointer::Down, Some((100., 100.)), 1.);
        let second = state.handle(2, Pointer::Down, Some((200., 100.)), 1.);
        assert_eq!(kinds(&second), ["touch Cancelled #1", "pinch Started 0.00"]);
        // 간격이 100에서 150으로: 5할 늘었다.
        let spread = state.handle(2, Pointer::Update, Some((250., 100.)), 1.);
        assert_eq!(kinds(&spread), ["pinch Moved 0.50"]);
        // 다시 100으로: 1/3 줄었다.
        let pinch = state.handle(2, Pointer::Update, Some((200., 100.)), 1.);
        assert_eq!(kinds(&pinch), ["pinch Moved -0.33"]);
        // 한 손가락을 떼면 핀치가 끝나고, 남은 손가락은 무시한다.
        let end = state.handle(2, Pointer::Up, None, 1.);
        assert_eq!(kinds(&end), ["pinch Ended 0.00"]);
        assert!(state.handle(1, Pointer::Update, Some((120., 100.)), 1.).is_empty());
        assert!(state.handle(1, Pointer::Up, None, 1.).is_empty());
        // 모두 떼고 나면 새 터치가 다시 시작된다.
        let again = state.handle(3, Pointer::Down, Some((5., 5.)), 1.);
        assert_eq!(kinds(&again), ["touch Started #3"]);
    }

    #[test]
    fn third_finger_and_lost_touches() {
        let state = TouchState::default();
        state.handle(1, Pointer::Down, Some((0., 0.)), 1.);
        state.handle(2, Pointer::Down, Some((50., 0.)), 1.);
        assert!(state.handle(3, Pointer::Down, Some((9., 9.)), 1.).is_empty());
        assert!(state.handle(3, Pointer::Update, Some((10., 9.)), 1.).is_empty());
        // 시스템이 가져간 단일 터치는 취소로 알린다.
        let single = TouchState::default();
        single.handle(7, Pointer::Down, Some((1., 1.)), 1.);
        assert_eq!(
            kinds(&single.handle(7, Pointer::Lost, None, 1.)),
            ["touch Cancelled #1"]
        );
    }

    #[test]
    fn positions_are_scaled_to_logical_pixels() {
        let state = TouchState::default();
        let down = state.handle(1, Pointer::Down, Some((300., 150.)), 1.5);
        let PlatformInput::Touch(event) = &down[0] else {
            panic!("터치가 아닙니다");
        };
        assert_eq!(
            (f32::from(event.position.x), f32::from(event.position.y)),
            (200., 100.)
        );
    }
}
