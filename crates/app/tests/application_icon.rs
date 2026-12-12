#[test]
fn ico_directory_contains_all_sizes_and_valid_payloads() {
    let ico = include_bytes!("../assets/app.ico");
    let word = |at| u16::from_le_bytes(ico[at..at + 2].try_into().unwrap());
    let dword = |at| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!((word(0), word(2), word(4)), (0, 1, 8));
    let mut next_offset = 6 + 8 * 16;
    for (index, size) in [16_usize, 20, 24, 32, 40, 48, 64, 256]
        .into_iter()
        .enumerate()
    {
        let at = 6 + index * 16;
        let dimension = if size == 256 { 0 } else { size as u8 };
        assert_eq!(&ico[at..at + 4], &[dimension, dimension, 0, 0]);
        assert_eq!((word(at + 4), word(at + 6)), (1, 32));
        let (length, offset) = (dword(at + 8), dword(at + 12));
        assert_eq!(offset, next_offset);
        let payload = &ico[offset..offset + length];
        if size == 256 {
            assert_eq!(payload, include_bytes!("../assets/app-256.png"));
            let image = image::load_from_memory(payload).unwrap();
            assert_eq!((image.width(), image.height()), (256, 256));
        } else {
            let mask_stride = size.div_ceil(32) * 4;
            assert_eq!(length, 40 + size * size * 4 + mask_stride * size);
            assert_eq!(
                (dword(offset), dword(offset + 4), dword(offset + 8)),
                (40, size, size * 2)
            );
            assert_eq!((word(offset + 12), word(offset + 14)), (1, 32));
            assert_eq!(dword(offset + 16), 0);
            let pixel = |x, y| {
                let at = 40 + ((size - 1 - y) * size + x) * 4;
                &payload[at..at + 4]
            };
            assert_eq!(pixel(0, 0)[3], 0);
            assert_eq!(pixel(size - 1, size - 1)[3], 0);
            assert_eq!(pixel(size / 2, size / 2)[3], 0);
            assert_eq!(pixel(size / 2, size / 5), &[0x38, 0x2B, 0x22, 0xFF]);
            // The narrow opening at two o'clock must survive small-size antialiasing.
            assert!(pixel(3 * size / 4, 11 * size / 32)[3] < 128);
            let mask = &payload[40 + size * size * 4..];
            assert_ne!(mask[(size - 1) * mask_stride] & 0x80, 0);
        }
        next_offset += length;
    }
    assert_eq!(next_offset, ico.len());
}

#[test]
fn axe_disc_has_clear_corners_a_central_hole_and_a_radial_slit() {
    let image = image::load_from_memory(include_bytes!("../assets/app-256.png"))
        .unwrap()
        .resize_exact(32, 32, image::imageops::FilterType::Triangle)
        .into_rgba8();
    let (w, h) = image.dimensions();
    let rgba = image.into_raw();
    assert_eq!((w, h, rgba.len()), (32, 32, 32 * 32 * 4));
    let px = |x: usize, y: usize| &rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
    assert_eq!(px(0, 0)[3], 0);
    assert_eq!(px(0, 31)[3], 0);
    assert_eq!(px(31, 0)[3], 0);
    assert_eq!(px(31, 31)[3], 0);
    assert_eq!(px(16, 6), &[0x22, 0x2B, 0x38, 0xFF]);
    assert_eq!(px(16, 16)[3], 0);
    assert!(px(24, 11)[3] < 128);
    assert_eq!(px(24, 7)[3], 255);
    assert_eq!(px(24, 15)[3], 255);
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 0 && p[3] < 255)
    );
}
