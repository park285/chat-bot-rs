use time::{Date, OffsetDateTime, UtcOffset};

pub const KST: UtcOffset = match UtcOffset::from_hms(9, 0, 0) {
    Ok(offset) => offset,
    Err(_) => panic!("KST offset is a valid UTC offset"),
};

pub const fn in_kst(at: OffsetDateTime) -> Option<OffsetDateTime> {
    at.checked_to_offset(KST)
}

pub fn kst_date(at: OffsetDateTime) -> Option<OffsetDateTime> {
    in_kst(at).map(|local| local.date().midnight().assume_offset(KST))
}

pub fn date_only(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}
