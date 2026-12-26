//! Pages of a character next to the backpack, the cube and the stash, and how an item record names them.

use std::ops::RangeInclusive;

/// Pages 0 to 4 are the game's own.
pub const EXTRA_PAGES: RangeInclusive<u8> = 5..=254;
/// The largest value of the record's three-bit page field, which holds the page plus one.
const LAST_FIELD: u8 = 7;
const LAST_FIELD_PAGE: u8 = LAST_FIELD - 1;
/// The largest value of the record's four-bit body location. In a record with [`LAST_FIELD`] eight bits follow it.
const LAST_BODY_LOC: u8 = 15;

/// The body location and page field of an item stored on `page` (0xFF: none). A stored item is worn nowhere, so from
/// page 6 on its body location counts further; [`split_body_loc`] tells how the record holds it.
pub fn stored_fields(page: u8, body_loc: u8) -> (u8, u8) {
    match page.checked_sub(LAST_FIELD_PAGE) {
        Some(further) if page != u8::MAX => (further, LAST_FIELD),
        _ => (body_loc, page.wrapping_add(1)),
    }
}

/// The four bits of a body location and, for a far page, the eight bits that end the position of the record.
pub fn split_body_loc(body_loc: u8, field: u8) -> (u8, Option<u8>) {
    let first = body_loc.min(LAST_BODY_LOC);
    (first, (field == LAST_FIELD && first == LAST_BODY_LOC).then(|| body_loc - first))
}

/// The page of a stored item; 0xFF: none.
pub fn stored_page(field: u8, body_loc: u8) -> u8 {
    if field == LAST_FIELD { LAST_FIELD_PAGE.saturating_add(body_loc) } else { field.wrapping_sub(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_comes_back_from_the_bits_of_its_record() {
        for page in (0..=*EXTRA_PAGES.end()).chain([u8::MAX]) {
            let (body_loc, field) = stored_fields(page, 3);
            let (first, further) = split_body_loc(body_loc, field);
            assert!(first < 16 && field < 8);
            assert_eq!(further.is_some(), (21..u8::MAX).contains(&page), "a near page keeps its short record");
            assert_eq!(stored_page(field, first + further.unwrap_or(0)), page);
        }
        assert_eq!(stored_page(7, u8::MAX), u8::MAX, "a record of a stranger names no page of the game");
        assert_eq!((stored_fields(6, 3), stored_fields(4, 3)), ((0, 7), (3, 5)), "the pages of older saves keep their fields");
    }
}
