//! Pages of a character next to the backpack, the cube and the stash, and how an item record names them.

use std::ops::RangeInclusive;

/// Pages 0 to 4 are the game's own.
pub const EXTRA_PAGES: RangeInclusive<u8> = 5..=21;
/// The largest value of the record's three-bit page field, which holds the page plus one.
const LAST_FIELD: u8 = 7;
const LAST_FIELD_PAGE: u8 = LAST_FIELD - 1;

/// The body location and page field of an item stored on `page` (0xFF: none). A stored item is worn nowhere, so from
/// page 6 on its body location counts further.
pub fn stored_fields(page: u8, body_loc: u8) -> (u8, u8) {
    match page.checked_sub(LAST_FIELD_PAGE) {
        Some(further) if page != u8::MAX => (further.min(15), LAST_FIELD),
        _ => (body_loc, page.wrapping_add(1)),
    }
}

/// The page of a stored item; 0xFF: none.
pub fn stored_page(field: u8, body_loc: u8) -> u8 {
    field.wrapping_sub(1).wrapping_add(if field == LAST_FIELD { body_loc } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_comes_back_from_four_and_three_bits() {
        for page in (0..=*EXTRA_PAGES.end()).chain([u8::MAX]) {
            let (body_loc, field) = stored_fields(page, 3);
            assert!(body_loc < 16 && field < 8);
            assert_eq!(stored_page(field, body_loc), page);
        }
        assert_eq!((stored_fields(6, 3), stored_fields(4, 3)), ((0, 7), (3, 5)), "the pages of older saves keep their fields");
    }
}
