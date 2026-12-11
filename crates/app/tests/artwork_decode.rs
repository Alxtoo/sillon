//! Shared decoder contracts preserved from the retired frontend's artwork suite.
use ytm_app::images::decode;

fn png(colour: [u8; 4], w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(w, h, image::Rgba(colour));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[test]
fn masks_preserve_alpha_crop_cover_and_handle_tiny_artwork() {
    let mut source = image::RgbaImage::from_pixel(6, 4, image::Rgba([255, 0, 0, 128]));
    for y in 0..4 {
        source.put_pixel(0, y, image::Rgba([0, 0, 255, 255]));
        source.put_pixel(5, y, image::Rgba([0, 0, 255, 255]));
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    source
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let rounded = decode(bytes.get_ref(), 4, 4, 2.).unwrap();
    assert_eq!(&rounded.rgba[40..44], &[255, 0, 0, 128]);
    assert!(rounded.rgba.as_chunks::<4>().0.iter().all(|p| p[2] == 0));
    let tiny = decode(&png([0, 255, 0, 128], 1, 1), 40, 40, 20.).unwrap();
    assert_eq!(tiny.rgba[3], 0);
    assert_eq!(tiny.rgba[(20 * 40 + 20) * 4 + 3], 128);
    assert!((1..128).contains(&tiny.rgba[(5 * 40 + 6) * 4 + 3]));
    assert!(decode(bytes.get_ref(), 0, 40, 4.).is_none());
    assert!(decode(bytes.get_ref(), 4097, 40, 4.).is_none());
    for radius in [f32::NAN, f32::INFINITY] {
        assert!(decode(bytes.get_ref(), 40, 40, radius).is_none());
    }
}
