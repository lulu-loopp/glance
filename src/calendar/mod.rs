//! The calendar: events of the calendars the user connects (a calendar of this PC's own, subscribed addresses, Google
//! and Outlook accounts), read, kept and changed. See `docs/calendar.md` for how it is laid out.

pub mod account;
pub mod caldav;
pub mod edit;
pub mod events;
pub mod federal;
pub mod google;
pub mod holidays;
pub mod ics;
pub mod local;
pub mod meeting;
pub mod oauth;
pub mod outlook;
pub mod remote;
pub mod repeat;
pub mod rule;
pub mod store;
pub mod subscribe;
pub mod values;
pub mod zone;
