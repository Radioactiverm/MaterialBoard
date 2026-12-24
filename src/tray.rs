use ksni::menu::{MenuItem, StandardItem};

use crate::system::APP_ID;
use crate::{Msg, post};

/// The logo at normal and high-density panel sizes, drawn by `build.rs`.
const ICONS: [(i32, &[u8]); 3] = [
    (
        22,
        include_bytes!(concat!(env!("OUT_DIR"), "/tray-22.argb")),
    ),
    (
        44,
        include_bytes!(concat!(env!("OUT_DIR"), "/tray-44.argb")),
    ),
    (
        64,
        include_bytes!(concat!(env!("OUT_DIR"), "/tray-64.argb")),
    ),
];

pub struct Tray;

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        APP_ID.into()
    }
    fn title(&self) -> String {
        "MaterialBoard".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        ICONS
            .map(|(size, argb)| ksni::Icon {
                width: size,
                height: size,
                data: argb.to_vec(),
            })
            .into()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        post(Msg::Show);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        fn item(label: &str, make: fn() -> Msg) -> MenuItem<Tray> {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |_| post(make())),
                ..Default::default()
            }
            .into()
        }
        vec![
            item("Open MaterialBoard", || Msg::Show),
            item("Stop all sounds", || Msg::StopAll),
            item("Mute or unmute my voice", || Msg::ToggleMute),
            MenuItem::Separator,
            item("Quit (removes the virtual mic)", || Msg::Quit),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;

    #[test]
    fn tray_icons_are_complete_and_visible() {
        for icon in Tray.icon_pixmap() {
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            let opaque = icon.data.chunks(4).filter(|p| p[0] == 255).count();
            assert!(opaque * 2 > icon.data.len() / 4, "mostly empty");
        }
    }
}
