//! Embedded vector SVG icon pack rendered natively on GPU via GPUI + resvg.
//! Includes the official `yap` mark and razor-sharp geometric window & audio icons.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, Hsla, Pixels, SharedString, Svg, prelude::*, svg};

pub struct YapAssets;

const YAP_MARK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 56 56"><path d="M20 12.75C22.9 12.75 25.25 15.1 25.25 18V23.5C25.25 26.75 27.25 28.75 30.75 28.75H31V18C31 15.1 33.35 12.75 36.25 12.75C39.15 12.75 41.5 15.1 41.5 18V27.5C41.5 31.25 40.5 34 38 37L33 42.75C31.1 44.95 27.775 45.175 25.575 43.275C23.375 41.375 23.15 38.05 25.05 35.85L27 33.625C19.25 32.5 14.75 28.75 14.75 22.75V18C14.75 15.1 17.1 12.75 20 12.75Z" fill="currentColor"/></svg>"#;

const WIN_MIN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><line x1="1.5" y1="6" x2="10.5" y2="6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/></svg>"#;

const WIN_MAX: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><rect x="1.75" y="1.75" width="8.5" height="8.5" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.2"/></svg>"#;

const WIN_RESTORE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><rect x="1.5" y="3.2" width="7" height="7" rx="1.2" fill="none" stroke="currentColor" stroke-width="1.15"/><path d="M3.5 3.2V2.6C3.5 1.95 4.05 1.4 4.7 1.4H9.3C9.95 1.4 10.5 1.95 10.5 2.6V7.2C10.5 7.85 9.95 8.4 9.3 8.4H8.5" fill="none" stroke="currentColor" stroke-width="1.15"/></svg>"#;

const WIN_CLOSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path d="M2 2L10 10M10 2L2 10" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>"#;

const SEARCH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="7.2" cy="7.2" r="4.8" fill="none" stroke="currentColor" stroke-width="1.45"/><line x1="10.8" y1="10.8" x2="14.2" y2="14.2" stroke="currentColor" stroke-width="1.55" stroke-linecap="round"/></svg>"#;

const BACK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M10 3.2L5.2 8L10 12.8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const PLUS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 3V13M3 8H13" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>"#;

const PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5 3.2L13 8L5 12.8V3.2Z" fill="currentColor" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/></svg>"#;

const STOP: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3.5" y="3.5" width="9" height="9" rx="1.8" fill="currentColor"/></svg>"#;

const MIC: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 1.9A2.5 2.5 0 0 1 10.5 4.4V7.2A2.5 2.5 0 0 1 5.5 7.2V4.4A2.5 2.5 0 0 1 8 1.9Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M3.4 7.4C3.4 10 5.4 11.8 8 11.8C10.6 11.8 12.6 10 12.6 7.4M8 11.8V14.2M5.9 14.2H10.1" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const MIC_OFF: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="5.5" y="2" width="5" height="7.5" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M3.5 7.5C3.5 10 5.5 11.8 8 11.8C10.5 11.8 12.5 10 12.5 7.5M8 11.8V14.2M2.5 2.5L13.5 13.5" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/></svg>"#;

const HEADPHONES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.6 9.4V8A5.4 5.4 0 0 1 13.4 8V9.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.4 9.8A1 1 0 0 1 3.4 8.8H4A1 1 0 0 1 5 9.8V12.6A1 1 0 0 1 4 13.6H3.4A1 1 0 0 1 2.4 12.6Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M11 9.8A1 1 0 0 1 12 8.8H12.6A1 1 0 0 1 13.6 9.8V12.6A1 1 0 0 1 12.6 13.6H12A1 1 0 0 1 11 12.6Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const SLIDERS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.4 2.4V5.2M3.4 9V13.6M8 2.4V7.6M8 11.4V13.6M12.6 2.4V3.6M12.6 7.4V13.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.1 5.6H4.7A.5.5 0 0 1 5.2 6.1V8.1A.5.5 0 0 1 4.7 8.6H2.1A.5.5 0 0 1 1.6 8.1V6.1A.5.5 0 0 1 2.1 5.6Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.7 8H9.3A.5.5 0 0 1 9.8 8.5V10.5A.5.5 0 0 1 9.3 11H6.7A.5.5 0 0 1 6.2 10.5V8.5A.5.5 0 0 1 6.7 8Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/><path d="M11.3 4H13.9A.5.5 0 0 1 14.4 4.5V6.5A.5.5 0 0 1 13.9 7H11.3A.5.5 0 0 1 10.8 6.5V4.5A.5.5 0 0 1 11.3 4Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

const SORT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5 3V13M5 3L3 5.2M5 3L7 5.2M11 13V3M11 13L9 10.8M11 13L13 10.8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const MORE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/></svg>"#;

const RESET: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.2 8A4.8 4.8 0 1 0 4.6 4.6L3 6.2M3 2.8V6.2H6.4" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const SETTINGS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 5H7.6M12 5H14M2 11H4M8.4 11H14" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="9.8" cy="5" r="2.1" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4"/><circle cx="6.2" cy="11" r="2.1" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4"/></svg>"##;

const GOAL_CLEAR: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2V14M2 8H14M3.8 3.8L12.2 12.2M12.2 3.8L3.8 12.2" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const GOAL_CLOSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2.5A5.5 5.5 0 1 0 8 13.5A5.500 5.500 0 1 0 8 2.5M8 6A2 2 0 1 0 8 10A2 2 0 1 0 8 6" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const GOAL_SOFT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 8C3.6 4 5.8 4 8 8C10.2 12 12.4 12 14.5 8" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const GOAL_DENSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.5 13.5V7H5.5V13.5M6.5 13.5V2.5H9.5V13.5M10.5 13.5V8.5H13.5V13.5" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const GOAL_OPEN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.5 8L13.5 2.5V13.5Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

const WAVE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 9.5C3.2 9.5 3.8 4.2 5.5 4.2C7.2 4.2 7.8 11.8 9.8 11.8C11.4 11.8 12.2 6.8 14.5 6.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>"#;

const LIST_VIEW: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.5 4.5H13.5M2.5 8H13.5M2.5 11.5H13.5" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/></svg>"#;

const I_CHEVRON_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4 6.2L8 10.2L12 6.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_CHEVRON_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M6.2 4L10.2 8L6.2 12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.2 8.4L6.6 11.8L12.8 4.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_CLOSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4 4L12 12M12 4L4 12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_TRASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4 5H12L11.3 12.6A1.2 1.2 0 0 1 10.1 13.7H5.9A1.2 1.2 0 0 1 4.7 12.6Z" fill="currentColor" fill-opacity="0.26"/><path d="M2.6 4.6H13.4M6 4.4V3.2A.8.8 0 0 1 6.8 2.4H9.2A.8.8 0 0 1 10 3.2V4.4M4 4.8L4.7 12.6A1.2 1.2 0 0 0 5.9 13.7H10.1A1.2 1.2 0 0 0 11.3 12.6L12 4.8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_POWER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2.2V7.6M4.7 4.3A5.2 5.2 0 1 0 11.3 4.3" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_CABLE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5.4 4H10.2A2 2 0 0 1 10.2 8H5.8A2 2 0 0 0 5.8 12H10.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="3.7" cy="4" r="1.7" fill="currentColor"/><circle cx="12.3" cy="12" r="1.7" fill="currentColor"/></svg>"##;
const I_GRID: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.4 2.2H5.8A1.2 1.2 0 0 1 7.0 3.4V5.8A1.2 1.2 0 0 1 5.8 7.0H3.4A1.2 1.2 0 0 1 2.2 5.8V3.4A1.2 1.2 0 0 1 3.4 2.2Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.2 2.2H12.6A1.2 1.2 0 0 1 13.8 3.4V5.8A1.2 1.2 0 0 1 12.6 7.0H10.2A1.2 1.2 0 0 1 9 5.8V3.4A1.2 1.2 0 0 1 10.2 2.2Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M3.4 9H5.8A1.2 1.2 0 0 1 7.0 10.2V12.6A1.2 1.2 0 0 1 5.8 13.8H3.4A1.2 1.2 0 0 1 2.2 12.6V10.2A1.2 1.2 0 0 1 3.4 9Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.2 9H12.6A1.2 1.2 0 0 1 13.8 10.2V12.6A1.2 1.2 0 0 1 12.6 13.8H10.2A1.2 1.2 0 0 1 9 12.6V10.2A1.2 1.2 0 0 1 10.2 9Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_SPEAKER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.2 6.8A.6.6 0 0 1 2.8 6.2H4.8L7.5 3.7A.5.5 0 0 1 8.3 4.1V11.9A.5.5 0 0 1 7.5 12.3L4.8 9.8H2.8A.6.6 0 0 1 2.2 9.2Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.7 6A2.9 2.9 0 0 1 10.7 10M12.6 4.1A5.6 5.6 0 0 1 12.6 11.9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_UPDATE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2.4V9.6M4.9 6.7L8 9.8L11.1 6.7M3 13.2H13" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_POPOUT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M9.4 2.6H13.4V6.6M13.2 2.8L8 8M6.6 3.4H3.4A.8.8 0 0 0 2.6 4.2V12.6A.8.8 0 0 0 3.4 13.4H11.8A.8.8 0 0 0 12.6 12.6V9.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_FOLDER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 4.6A1.3 1.3 0 0 1 3.3 3.3H5.9L7.6 5H12.7A1.3 1.3 0 0 1 14 6.3V11.6A1.3 1.3 0 0 1 12.7 12.9H3.3A1.3 1.3 0 0 1 2 11.6Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EDIT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3 13L3.7 10.1L10.7 3.1A1.55 1.55 0 0 1 12.9 5.3L5.9 12.3Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_DRAG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><g fill="currentColor"><circle cx="6" cy="4" r="1.1"/><circle cx="10" cy="4" r="1.1"/><circle cx="6" cy="8" r="1.1"/><circle cx="10" cy="8" r="1.1"/><circle cx="6" cy="12" r="1.1"/><circle cx="10" cy="12" r="1.1"/></g></svg>"##;
const I_EQ_LOW_CUT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 13C5 13 5 5 8.5 5H14.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_HIGH_CUT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M14 13C11 13 11 5 7.5 5H1.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_LOW_SHELF: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 4.5H4C7 4.5 8 11 11 11H14.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_HIGH_SHELF: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M14.5 4.5H12C9 4.5 8 11 5 11H1.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_BELL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 11.5C5.5 11.5 6 4 8 4S10.5 11.5 14.5 11.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_NOTCH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 4.5H4.5C7 4.5 7.3 12.5 8 12.5S9 4.5 11.5 4.5H14.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_BAND_PASS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 13C5.5 13 5 4 8 4S10.5 13 14 13" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ_TILT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 11.5C6 11.5 10 4.5 14.5 4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_LINK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M6.8 9.2A2.6 2.6 0 0 0 10.5 9.2L12.9 6.8A2.6 2.6 0 0 0 9.2 3.1L8.2 4.1M9.2 6.8A2.6 2.6 0 0 0 5.5 6.8L3.1 9.2A2.6 2.6 0 0 0 6.8 12.9L7.8 11.9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_IMAGE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="10" rx="2" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.4"/><path d="M2.6 11.4L6 8.2L8.6 10.6L10.4 9L13.4 11.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="10.4" cy="6.2" r="1.1" fill="currentColor"/></svg>"##;
const I_SCISSORS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="4.2" cy="4.2" r="1.9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="4.2" cy="11.8" r="1.9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M5.8 5.3L13.6 11.6M5.8 10.7L13.6 4.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_CLOCK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4"/><path d="M8 4.6V8L10.3 9.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_SIDES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5 5L2 8L5 11M11 5L14 8L11 11M2.4 8H13.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_APP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.2 6.2H13.8V11.6A1.8 1.8 0 0 1 12 13.4H4A1.8 1.8 0 0 1 2.2 11.6Z" fill="currentColor" fill-opacity="0.26"/><path d="M4 2.6H12A1.8 1.8 0 0 1 13.8 4.4V11.6A1.8 1.8 0 0 1 12 13.4H4A1.8 1.8 0 0 1 2.2 11.6V4.4A1.8 1.8 0 0 1 4 2.6ZM2.4 6.2H13.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_SPARKLE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2L9.4 6.6L14 8L9.4 9.4L8 14L6.6 9.4L2 8L6.6 6.6Z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_GATE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4.9 12.4V5.4A1.2 1.2 0 0 1 6.1 4.2H9.9A1.2 1.2 0 0 1 11.1 5.4V12.4" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M1.8 12.4H4.9M11.1 12.4H14.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_COMPRESS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.4 8H13.6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 1.6V5.2M5.9 3.5L8 5.5L10.1 3.5M8 14.4V10.8M5.9 12.5L8 10.5L10.1 12.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_LIMIT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.2 3H13.8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M2 13C4.6 13 3.9 6.4 6.4 6.4H9.6C12.1 6.4 11.4 13 14 13" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_GAIN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8.6" r="3.3" fill="currentColor" fill-opacity="0.26"/><path d="M3.9 12.9A6 6 0 1 1 12.1 12.9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 8.6L10.7 5.9" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_CUT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 12.8C5.2 12.8 4.6 4.8 8 4.8H14V12.8Z" fill="currentColor" fill-opacity="0.26"/><path d="M2 12.8C5.2 12.8 4.6 4.8 8 4.8H14" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_STAR_FULL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2.2L9.7 5.8L13.7 6.3L10.8 9.1L11.5 13.1L8 11.2L4.5 13.1L5.2 9.1L2.3 6.3L6.3 5.8Z" fill="currentColor" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_STAR: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 2.2L9.7 5.8L13.7 6.3L10.8 9.1L11.5 13.1L8 11.2L4.5 13.1L5.2 9.1L2.3 6.3L6.3 5.8Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_EQ: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.8 8.6C4 8.6 3.9 4 5.7 4C7.7 4 7.9 11.4 10.3 11.4C12 11.4 12.1 7.4 14.2 7.4V13.4H1.8Z" fill="currentColor" fill-opacity="0.26"/><path d="M1.8 8.6C4 8.6 3.9 4 5.7 4C7.7 4 7.9 11.4 10.3 11.4C12 11.4 12.1 7.4 14.2 7.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="5.7" cy="4" r="1.7" fill="currentColor"/><circle cx="10.3" cy="11.4" r="1.7" fill="currentColor"/></svg>"##;
const I_DENOISE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.4 6.4V9.6M5.2 3V13M8 5.2V10.8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><circle cx="10.8" cy="8" r="1.0" fill="currentColor"/><circle cx="13.5" cy="8" r="0.8" fill="currentColor"/></svg>"##;
const I_PLUGIN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5.7 1.8V4.8M10.3 1.8V4.8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M4.2 4.9H11.8A.6.6 0 0 1 12.4 5.5V7.3A4.4 4.4 0 0 1 3.6 7.3V5.5A.6.6 0 0 1 4.2 4.9Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 11.8V14.3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_KEYBOARD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.4 3.8H12.6A1.8 1.8 0 0 1 14.4 5.6V10.4A1.8 1.8 0 0 1 12.6 12.2H3.4A1.8 1.8 0 0 1 1.6 10.4V5.6A1.8 1.8 0 0 1 3.4 3.8Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="4.6" cy="6.7" r="0.85" fill="currentColor"/><circle cx="8" cy="6.7" r="0.85" fill="currentColor"/><circle cx="11.4" cy="6.7" r="0.85" fill="currentColor"/><path d="M5.6 9.6H10.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_PITCH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4.6 13V3.2M2 5.8L4.6 3.2L7.2 5.8M11.4 3V12.8M8.8 10.2L11.4 12.8L14 10.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_REVERB: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="4.2" cy="8" r="1.9" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4"/><path d="M8.2 4.7A5 5 0 0 1 8.2 11.3M11.2 2.9A8.4 8.4 0 0 1 11.2 13.1" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"##;
const I_DELAY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.6 3V13M6.4 4.8V11.2M10.2 6.2V9.8M13.6 7.3V8.7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>"##;
const I_DOUBLER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="2.4" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4"/><path d="M4.4 4.4A5 5 0 0 0 4.4 11.6M11.6 4.4A5 5 0 0 1 11.6 11.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/></svg>"##;
const I_SATURATION: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 1.9C8.6 4.6 12.2 6 12.2 9.6A4.2 4.2 0 0 1 3.8 9.6C3.8 7.9 4.8 7 5.5 6C6 7 6.6 7.3 7 7.2C7.5 5.6 7.2 3.6 8 1.9Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/></svg>"##;
const I_TUNE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.4 11.6H4.8M6.8 8H9.2M11.2 4.4H13.6" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/></svg>"##;
const I_GEAR: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="4.3" fill="none" stroke="currentColor" stroke-width="1.5"/><circle cx="8" cy="8" r="1.5" fill="currentColor"/><path d="M8 3.4V1.6M8 14.4V12.6M3.4 8H1.6M14.4 8H12.6M4.75 4.75L3.5 3.5M12.5 12.5L11.25 11.25M4.75 11.25L3.5 12.5M12.5 3.5L11.25 4.75" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>"##;
const I_INFO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6.1" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4"/><path d="M8 7.6V11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><circle cx="8" cy="5.1" r="1" fill="currentColor"/></svg>"##;
const I_APPEARANCE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M8 2A6 6 0 0 1 8 14Z" fill="currentColor"/></svg>"##;
const I_STORE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3 7.6V12.2A1.2 1.2 0 0 0 4.2 13.4H11.8A1.2 1.2 0 0 0 13 12.2V7.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M3.4 2.6H12.6L14.2 6A1.55 1.55 0 0 1 11.1 6.4A1.55 1.55 0 0 1 8 6.4A1.55 1.55 0 0 1 4.9 6.4A1.55 1.55 0 0 1 1.8 6Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.6 13.2V10.4H9.4V13.2" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_UP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 13V3.4M4 7.2L8 3.2L12 7.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 3V12.6M4 8.8L8 12.8L12 8.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_COPY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M7 5.6H12A1.4 1.4 0 0 1 13.4 7V12A1.4 1.4 0 0 1 12 13.4H7A1.4 1.4 0 0 1 5.6 12V7A1.4 1.4 0 0 1 7 5.6Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.4 2.6H4A1.4 1.4 0 0 0 2.6 4V10.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const I_PASTE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4.6 3.4H11.4A1.4 1.4 0 0 1 12.8 4.8V12.4A1.4 1.4 0 0 1 11.4 13.8H4.6A1.4 1.4 0 0 1 3.2 12.4V4.8A1.4 1.4 0 0 1 4.6 3.4Z" fill="currentColor" fill-opacity="0.26" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.2 2.3H9.8V4.4H6.2ZM5.8 7.8H10.2M5.8 10.6H8.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

impl AssetSource for YapAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: Option<&'static [u8]> = match path {
            "icons/yap-mark.svg" => Some(YAP_MARK),
            "services/chatgpt.svg" => Some(include_bytes!("../../assets/services/chatgpt.svg")),
            "services/claude.svg" => Some(include_bytes!("../../assets/services/claude.svg")),
            "services/claude-code.svg" => {
                Some(include_bytes!("../../assets/services/claude-code.svg"))
            }
            "services/codex.svg" => Some(include_bytes!("../../assets/services/codex.svg")),
            "services/cursor.svg" => Some(include_bytes!("../../assets/services/cursor.svg")),
            "services/muse.svg" => Some(include_bytes!("../../assets/services/muse.svg")),
            "services/vscode.svg" => Some(include_bytes!("../../assets/services/vscode.svg")),
            "services/mcp.svg" => Some(include_bytes!("../../assets/services/mcp.svg")),
            "icons/win-min.svg" => Some(WIN_MIN),
            "icons/win-max.svg" => Some(WIN_MAX),
            "icons/win-restore.svg" => Some(WIN_RESTORE),
            "icons/win-close.svg" => Some(WIN_CLOSE),
            "icons/search.svg" => Some(SEARCH),
            "icons/goal-clear.svg" => Some(GOAL_CLEAR),
            "icons/goal-close.svg" => Some(GOAL_CLOSE),
            "icons/goal-soft.svg" => Some(GOAL_SOFT),
            "icons/goal-dense.svg" => Some(GOAL_DENSE),
            "icons/goal-open.svg" => Some(GOAL_OPEN),
            "icons/back.svg" => Some(BACK),
            "icons/plus.svg" => Some(PLUS),
            "icons/play.svg" => Some(PLAY),
            "icons/stop.svg" => Some(STOP),
            "icons/mic.svg" => Some(MIC),
            "icons/mic-off.svg" => Some(MIC_OFF),
            "icons/headphones.svg" => Some(HEADPHONES),
            "icons/sliders.svg" => Some(SLIDERS),
            "icons/sort.svg" => Some(SORT),
            "icons/more.svg" => Some(MORE),
            "icons/reset.svg" => Some(RESET),
            "icons/settings.svg" => Some(SETTINGS),
            "icons/wave.svg" => Some(WAVE),
            "icons/list.svg" => Some(LIST_VIEW),
            "icons/chevron-down.svg" => Some(I_CHEVRON_DOWN),
            "icons/chevron-right.svg" => Some(I_CHEVRON_RIGHT),
            "icons/check.svg" => Some(I_CHECK),
            "icons/close.svg" => Some(I_CLOSE),
            "icons/trash.svg" => Some(I_TRASH),
            "icons/power.svg" => Some(I_POWER),
            "icons/cable.svg" => Some(I_CABLE),
            "icons/grid.svg" => Some(I_GRID),
            "icons/speaker.svg" => Some(I_SPEAKER),
            "icons/update.svg" => Some(I_UPDATE),
            "icons/popout.svg" => Some(I_POPOUT),
            "icons/folder.svg" => Some(I_FOLDER),
            "icons/edit.svg" => Some(I_EDIT),
            "icons/drag.svg" => Some(I_DRAG),
            "icons/eq-low-cut.svg" => Some(I_EQ_LOW_CUT),
            "icons/eq-high-cut.svg" => Some(I_EQ_HIGH_CUT),
            "icons/eq-low-shelf.svg" => Some(I_EQ_LOW_SHELF),
            "icons/eq-high-shelf.svg" => Some(I_EQ_HIGH_SHELF),
            "icons/eq-bell.svg" => Some(I_EQ_BELL),
            "icons/eq-notch.svg" => Some(I_EQ_NOTCH),
            "icons/eq-band-pass.svg" => Some(I_EQ_BAND_PASS),
            "icons/eq-tilt.svg" => Some(I_EQ_TILT),
            "icons/link.svg" => Some(I_LINK),
            "icons/image.svg" => Some(I_IMAGE),
            "icons/scissors.svg" => Some(I_SCISSORS),
            "icons/clock.svg" => Some(I_CLOCK),
            "icons/sides.svg" => Some(I_SIDES),
            "icons/app.svg" => Some(I_APP),
            "icons/sparkle.svg" => Some(I_SPARKLE),
            "icons/gate.svg" => Some(I_GATE),
            "icons/compress.svg" => Some(I_COMPRESS),
            "icons/limit.svg" => Some(I_LIMIT),
            "icons/gain.svg" => Some(I_GAIN),
            "icons/cut.svg" => Some(I_CUT),
            "icons/star-full.svg" => Some(I_STAR_FULL),
            "icons/star.svg" => Some(I_STAR),
            "icons/eq.svg" => Some(I_EQ),
            "icons/denoise.svg" => Some(I_DENOISE),
            "icons/plugin.svg" => Some(I_PLUGIN),
            "icons/keyboard.svg" => Some(I_KEYBOARD),
            "icons/pitch.svg" => Some(I_PITCH),
            "icons/reverb.svg" => Some(I_REVERB),
            "icons/delay.svg" => Some(I_DELAY),
            "icons/doubler.svg" => Some(I_DOUBLER),
            "icons/saturation.svg" => Some(I_SATURATION),
            "icons/tune.svg" => Some(I_TUNE),
            "icons/gear.svg" => Some(I_GEAR),
            "icons/info.svg" => Some(I_INFO),
            "icons/appearance.svg" => Some(I_APPEARANCE),
            "icons/store.svg" => Some(I_STORE),
            "icons/up.svg" => Some(I_UP),
            "icons/down.svg" => Some(I_DOWN),
            "icons/copy.svg" => Some(I_COPY),
            "icons/paste.svg" => Some(I_PASTE),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn icon(path: &'static str, size_px: Pixels, color: Hsla) -> Svg {
    svg().path(path).size(size_px).text_color(color).flex_none()
}
