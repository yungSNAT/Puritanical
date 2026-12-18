#![no_main]

use libfuzzer_sys::fuzz_target;
use puritanical_core::{compress, filters, mode, sections};

fn decode_utf16(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_le_bytes(chunk))
        .collect()
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }

    let selector = data[0];
    let size_byte = data[1];
    let units = decode_utf16(&data[2..]);
    let split = units.len() / 2;
    let (left, right) = units.split_at(split);
    let spill = ((selector & 4) != 0).then_some(left);

    let _ = mode::requested_mode(&units);
    let _ = sections::filter_sections(&units, (selector & 1) != 0, (selector & 2) != 0, None, None);
    let _ = sections::is_old_statusline_command(&units);
    let _ = sections::is_owned_statusline_command(&units);

    let _ = compress::strip_ansi(&units);
    let _ = compress::minify_json(&units);
    let _ = compress::scrub(&units);
    let _ = compress::contains_credential(&units);
    let _ = compress::find_salvage_match(&units);
    let _ = compress::salvage_line(&units);
    let _ = compress::unsafe_tool_name(left);
    let _ = compress::duplicate_marker(left, right, (selector & 8) != 0);

    let max_chars = if (selector & 16) != 0 {
        usize::from(size_byte & 0x3f)
    } else {
        usize::from(size_byte & 0x3f).saturating_mul(64)
    };
    let head = usize::from((selector >> 5) & 0x07);
    let tail = usize::from((size_byte >> 6) & 0x03);
    let _ = compress::compress(&units, max_chars, head, tail, spill);
    let _ = compress::bound_for_opencode(&units, spill, max_chars);

    let _ = filters::env_assign_end(left, 0);
    let _ = filters::kinds_for(left);
    let _ = filters::kinds_for_csv(left);
    let _ = filters::wrappable(left);
    let _ = filters::filter_command(left, right, spill);
});
