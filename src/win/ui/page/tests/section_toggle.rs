use super::*;
use crate::win::ui::{control, scale};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::MapWindowPoints;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChildWindowFromPoint, DestroyWindow, GetDlgCtrlID, GetWindowRect, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos, WM_MOUSEMOVE,
};

fn check_headers(render: impl Fn(&HashMap<SectionKey, bool>, i32) -> Surface) {
    let types = KINDS.map(|k| (SectionKey::Kind(k), id::SECTION_KIND + kind_index(k) as i32));
    for (key, n) in types.into_iter().chain([(SectionKey::WhatToSync, id::SECTION_WHAT), (SectionKey::NeverSynced, id::SECTION_NEVER)]) {
        for w in [344, 900] {
            let geometry = |open| {
                let s = render(&[(key, open)].into(), w);
                fits_in(&s, w);
                let head = item(&s, n);
                assert!(matches!(head.look, Look::Section { open: shown, .. } if shown == open));
                let middle = head.at[1] + head.at[3] / 2;
                let band = s.row_bands.iter().find(|b| (b.at[1]..b.at[1] + b.at[3]).contains(&middle)).expect("header hover area");
                let switch = match key {
                    SectionKey::Kind(k) => Some(item(&s, id::KIND_SWITCH + kind_index(k) as i32).clone()),
                    _ => None,
                };
                (head.at, band.at, switch)
            };
            let closed = geometry(false);
            let ([x, y, _, h], band, _) = closed;
            assert_eq!(h, 56, "{key:?} at {w}: closed height");
            assert_eq!(band, [x + 1, y + 1, w - 2 * x - 2, h - 2], "{key:?} at {w}: the full card inside its border can light up");
            assert_eq!(geometry(true), closed, "{key:?} at {w}: opening moved the click target, hover area or switch");
        }
    }
}

#[test]
fn saved_headers_stay_under_the_pointer() {
    let mut view = four_types();
    view.kinds[0].found = Some(11);
    view.kinds[0].on = false;
    view.kinds[1].rows[0].copies = vec![copy_fixture("copilot", "Copilot", false), copy_fixture("team", "Team", false)];
    view.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "never synced".into() });
    let mut source = source_cfg("o/a");
    source.set_type(SourceKind::Skills, Some(false));
    check_headers(|sections, w| page_with(&view, &source, &HashSet::new(), sections, w));
}

#[test]
fn draft_headers_stay_under_the_pointer() {
    let mut preview = location_preview(true);
    preview.inventory.not_synced.push(crate::inventory::NotSynced { path: "AGENTS.md".into(), reason: "never synced" });
    let settings = preview.source.clone();
    let input = std::sync::Arc::new(crate::app::DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
    let draft = SourceDraft { input, settings, previous_preview: None, stage: DraftStage::Reviewed(preview_snapshot(preview)) };
    check_headers(|sections, w| {
        source_preview(
            &PreviewPage { draft: &draft, global: &GlobalSettings::default(), default: DEFAULT_INTERVAL, now: NOW, toggled: &HashSet::new(), sections },
            w,
            &fit,
        )
    });
}

/// Compare the ink with the empty gap beside the chevron on the same scan line, not with a chosen text or background colour.
fn header_ink(hwnd: HWND, h: i32, columns: std::ops::Range<i32>) -> Vec<[i32; 2]> {
    let stride = columns.len() + 1;
    let points: Vec<_> = (3..h - 3).flat_map(|y| std::iter::once((25, y)).chain(columns.clone().map(move |x| (x, y)))).collect();
    let colors = control::tests::printed_colors(hwnd, &points);
    points
        .chunks_exact(stride)
        .zip(colors.chunks_exact(stride))
        .flat_map(|(points, row)| points.iter().zip(row).filter_map(|(&(x, y), &color)| (color != row[0]).then_some([x, y])))
        .collect()
}

#[test]
fn a_scrolled_narrow_header_with_a_summary_keeps_its_title_chevron_and_click_target() {
    let mut cfg = destination_fixture();
    cfg.set_source_route("a", "custom-1", SourceKind::Skills, Some(true)).unwrap();
    let catalogue = cfg.destination_list();
    let views = source_destination_fixture(&cfg, &catalogue);
    let data = SourceDestinations { catalogue: &views, ..SourceDestinations::default() };
    let [closed, expanded] = [false, true].map(|open| source_with_destination_fixture(&data, open, vec![], 344));
    let n = id::SECTION_WHAT;
    assert!(matches!(item(&closed, n).look, Look::Section { summary: Some(_), .. }));
    theme::with_light_theme(|| check_scrolled_header(closed, expanded, n));
}

fn check_scrolled_header(closed: Surface, expanded: Surface, n: i32) {
    let [x, y, _, h] = item(&closed, n).at;
    let (top, panel) = control::tests::test_panel();
    let dpi = unsafe { GetDpiForWindow(panel) };
    unsafe { SetWindowPos(panel, std::ptr::null_mut(), 0, 0, scale(361, dpi), scale(140, dpi), SWP_NOACTIVATE | SWP_NOZORDER) };
    control::set(panel, closed);
    control::reveal(panel, control::child(panel, n));
    let scroll = control::scroll_offset(panel);
    assert!(scroll > 0);
    let pointer = POINT { x: scale(x + 9, dpi), y: scale(y + h - 4, dpi) - scroll };
    let inspect = || {
        let head = control::child(panel, n);
        let mut rect = RECT::default();
        assert_ne!(unsafe { GetWindowRect(head, &mut rect) }, 0);
        let h = (rect.bottom - rect.top) * 96 / dpi as i32;
        let screen = |[x, y]: [i32; 2]| [rect.left + scale(x, dpi), rect.top + scale(y, dpi)];
        let title = screen(*header_ink(head, h, 50..80).first().expect("ink at the start of the title"));
        let arrow = header_ink(head, h, 5..24);
        let chevron = screen([0, 1].map(|axis| {
            let positions = arrow.iter().map(|p| p[axis]);
            (positions.clone().min().expect("visible chevron") + positions.max().unwrap()) / 2
        }));
        let target = unsafe { GetDlgCtrlID(ChildWindowFromPoint(panel, pointer)) };
        let lit = target == n && {
            let mut p = pointer;
            unsafe { MapWindowPoints(panel, head, &mut p, 1) };
            let sample = || control::tests::printed_colors(head, &[(p.x * 96 / dpi as i32, p.y * 96 / dpi as i32)]);
            let rest = sample();
            unsafe { SendMessageW(head, WM_MOUSEMOVE, 0, ((p.y << 16) | p.x) as isize) };
            let changed = rest != sample();
            unsafe { SendMessageW(head, WM_MOUSELEAVE, 0, 0) };
            changed
        };
        (title, chevron, (target, lit))
    };
    let before = inspect();
    control::set(panel, expanded);
    let after = inspect();
    unsafe { DestroyWindow(top) };
    assert_eq!(before.2, (n, true), "the point inside the closed lower edge clicks and lights up the header");
    assert_eq!((after.0, after.2), (before.0, before.2), "opening moved the visible title or the target at the stationary pointer");
    // The two arrow glyphs have different ink; rotating the chevron must not move its centre out of its slot.
    assert!(after.1.into_iter().zip(before.1).all(|(a, b)| (a - b).abs() <= scale(2, dpi)), "chevron moved from {:?} to {:?}", before.1, after.1);
}
