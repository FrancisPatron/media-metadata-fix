use chrono::{DateTime, Utc};
use exif::{Field, In, Rational, Reader, Tag, Value};
use png::{Decoder, Encoder};
use std::fs;
use std::io::{BufReader, BufWriter, Cursor, Read, Write};

pub fn update_png_metadata(
    input_path: &str,
    output_path: Option<&str>,
    latitude: f64,
    longitude: f64,
    altitude: f64,
    datetime: DateTime<Utc>,
) -> Result<(), Box<dyn std::error::Error>> {
    let exif_buf = create_exif_data(latitude, longitude, altitude, datetime)?;
    let decoder = Decoder::new(BufReader::new(fs::File::open(input_path).unwrap()));
    let mut reader = decoder.read_info()?;

    let out_file = fs::File::create(output_path.unwrap_or(input_path))?;
    let mut w = BufWriter::new(out_file);
    let mut encoder = Encoder::new(&mut w, reader.info().width, reader.info().height);
    encoder.set_color(reader.info().color_type);
    encoder.set_depth(reader.info().bit_depth);

    let mut writer = encoder.write_header()?;

    let chunk_type = png::chunk::ChunkType(*b"eXIf");
    writer.write_chunk(chunk_type, &exif_buf)?;

    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf)?;
    writer.write_image_data(&buf)?;
    writer.finish()?;

    Ok(())
}

pub fn update_jpeg_metadata(
    input_path: &str,
    output_path: Option<&str>,
    latitude: f64,
    longitude: f64,
    altitude: f64,
    datetime: DateTime<Utc>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = fs::File::open(input_path)?;
    let mut jpeg_data = Vec::new();
    file.read_to_end(&mut jpeg_data)?;

    if jpeg_data.len() < 2 || jpeg_data[0] != 0xFF || jpeg_data[1] != 0xD8 {
        return Err("Invalid JPEG file".into());
    }

    let mut cursor = Cursor::new(&jpeg_data);
    let exif_reader = Reader::new();

    let exif_buf = match exif_reader.read_from_container(&mut cursor) {
        Ok(existing_exif) => {
            update_existing_exif(existing_exif, latitude, longitude, altitude, datetime)?
        }
        Err(_) => create_exif_data(latitude, longitude, altitude, datetime)?,
    };

    let mut output_data = Vec::new();
    output_data.extend_from_slice(&jpeg_data[0..2]);

    let mut i = 2;
    let mut exif_inserted = false;

    while i < jpeg_data.len() {
        if i + 1 >= jpeg_data.len() || jpeg_data[i] != 0xFF {
            if !exif_inserted {
                insert_exif(&mut output_data, &exif_buf);
                exif_inserted = true;
            }
            output_data.extend_from_slice(&jpeg_data[i..]);
            break;
        }

        let marker = jpeg_data[i + 1];

        match marker {
            0xE1 => {
                if i + 3 >= jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }
                let length = ((jpeg_data[i + 2] as u16) << 8) | (jpeg_data[i + 3] as u16);
                if i + 2 + length as usize > jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }

                i += 2 + length as usize;

                if !exif_inserted {
                    insert_exif(&mut output_data, &exif_buf);
                    exif_inserted = true;
                }
            }
            0xE0 => {
                if i + 3 >= jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }
                let length = ((jpeg_data[i + 2] as u16) << 8) | (jpeg_data[i + 3] as u16);
                if i + 2 + length as usize > jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }

                output_data.extend_from_slice(&jpeg_data[i..i + 2 + length as usize]);
                i += 2 + length as usize;

                if !exif_inserted {
                    insert_exif(&mut output_data, &exif_buf);
                    exif_inserted = true;
                }
            }
            0xDA => {
                if !exif_inserted {
                    insert_exif(&mut output_data, &exif_buf);
                }
                output_data.extend_from_slice(&jpeg_data[i..]);
                break;
            }
            _ if marker >= 0xE2 && marker <= 0xEF => {
                if i + 3 >= jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }
                let length = ((jpeg_data[i + 2] as u16) << 8) | (jpeg_data[i + 3] as u16);
                if i + 2 + length as usize > jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }

                output_data.extend_from_slice(&jpeg_data[i..i + 2 + length as usize]);
                i += 2 + length as usize;
            }
            _ if (marker >= 0xC0 && marker <= 0xFE) && marker != 0xD8 && marker != 0xD9 => {
                if i + 3 >= jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }
                let length = ((jpeg_data[i + 2] as u16) << 8) | (jpeg_data[i + 3] as u16);
                if i + 2 + length as usize > jpeg_data.len() {
                    output_data.extend_from_slice(&jpeg_data[i..]);
                    break;
                }

                output_data.extend_from_slice(&jpeg_data[i..i + 2 + length as usize]);
                i += 2 + length as usize;
            }
            _ => {
                output_data.push(jpeg_data[i]);
                i += 1;
            }
        }
    }

    let out_file = fs::File::create(output_path.unwrap_or(input_path))?;
    let mut writer = BufWriter::new(out_file);
    writer.write_all(&output_data)?;

    Ok(())
}

fn update_existing_exif(
    exif: exif::Exif,
    latitude: f64,
    longitude: f64,
    altitude: f64,
    datetime: DateTime<Utc>,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut fields: Vec<Field> = exif.fields().map(|f| f.clone()).collect();

    let lat_deg = latitude.abs().floor();
    let lat_min = (latitude.abs() - lat_deg) * 60.0;
    let lat_min_whole = lat_min.floor();
    let lat_sec = (lat_min - lat_min_whole) * 60.0;

    let lat_ref = if latitude >= 0.0 { "N" } else { "S" };

    fields.retain(|f| f.tag != Tag::GPSLatitude && f.tag != Tag::GPSLatitudeRef);

    fields.push(Field {
        tag: Tag::GPSLatitudeRef,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![lat_ref.as_bytes().to_vec()]),
    });

    fields.push(Field {
        tag: Tag::GPSLatitude,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![
            Rational {
                num: lat_deg as u32,
                denom: 1,
            },
            Rational {
                num: lat_min_whole as u32,
                denom: 1,
            },
            Rational {
                num: (lat_sec * 1000000.0) as u32,
                denom: 1000000,
            },
        ]),
    });

    let lon_deg = longitude.abs().floor();
    let lon_min = (longitude.abs() - lon_deg) * 60.0;
    let lon_min_whole = lon_min.floor();
    let lon_sec = (lon_min - lon_min_whole) * 60.0;

    let lon_ref = if longitude >= 0.0 { "E" } else { "W" };

    fields.retain(|f| f.tag != Tag::GPSLongitude && f.tag != Tag::GPSLongitudeRef);

    fields.push(Field {
        tag: Tag::GPSLongitudeRef,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![lon_ref.as_bytes().to_vec()]),
    });

    fields.push(Field {
        tag: Tag::GPSLongitude,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![
            Rational {
                num: lon_deg as u32,
                denom: 1,
            },
            Rational {
                num: lon_min_whole as u32,
                denom: 1,
            },
            Rational {
                num: (lon_sec * 1000000.0) as u32,
                denom: 1000000,
            },
        ]),
    });

    fields.retain(|f| f.tag != Tag::GPSAltitude && f.tag != Tag::GPSAltitudeRef);

    fields.push(Field {
        tag: Tag::GPSAltitude,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![Rational {
            num: (altitude.abs() * 1000.0) as u32,
            denom: 1000,
        }]),
    });

    fields.push(Field {
        tag: Tag::GPSAltitudeRef,
        ifd_num: In::PRIMARY,
        value: Value::Byte(vec![if altitude >= 0.0 { 0 } else { 1 }]),
    });

    let datetime_str = datetime.format("%Y:%m:%d %H:%M:%S").to_string();

    fields.retain(|f| {
        f.tag != Tag::DateTime && f.tag != Tag::DateTimeOriginal && f.tag != Tag::DateTimeDigitized
    });

    fields.push(Field {
        tag: Tag::DateTime,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![datetime_str.as_bytes().to_vec()]),
    });

    fields.push(Field {
        tag: Tag::DateTimeOriginal,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![datetime_str.as_bytes().to_vec()]),
    });

    fields.push(Field {
        tag: Tag::DateTimeDigitized,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![datetime_str.as_bytes().to_vec()]),
    });

    let mut writer = exif::experimental::Writer::new();
    for field in &fields {
        writer.push_field(field);
    }

    let mut tiff_buf = Cursor::new(Vec::new());
    writer.write(&mut tiff_buf, false)?;
    let tiff_data = tiff_buf.into_inner();

    let mut buf = Vec::new();
    buf.extend_from_slice(b"Exif\0\0");
    buf.extend_from_slice(&tiff_data);

    Ok(buf)
}

fn create_exif_data(
    latitude: f64,
    longitude: f64,
    altitude: f64,
    datetime: DateTime<Utc>,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut writer = exif::experimental::Writer::new();

    let gps_version_field = Field {
        tag: Tag::GPSVersionID,
        ifd_num: In::PRIMARY,
        value: Value::Byte(vec![2, 3, 0, 0]),
    };
    writer.push_field(&gps_version_field);

    let lat_deg = latitude.abs().floor();
    let lat_min = (latitude.abs() - lat_deg) * 60.0;
    let lat_min_whole = lat_min.floor();
    let lat_sec = (lat_min - lat_min_whole) * 60.0;

    let lat_ref = if latitude >= 0.0 { "N" } else { "S" };
    let lat_ref_field = Field {
        tag: Tag::GPSLatitudeRef,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![lat_ref.as_bytes().to_vec()]),
    };
    writer.push_field(&lat_ref_field);

    let lat_field = Field {
        tag: Tag::GPSLatitude,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![
            Rational {
                num: lat_deg as u32,
                denom: 1,
            },
            Rational {
                num: lat_min_whole as u32,
                denom: 1,
            },
            Rational {
                num: (lat_sec * 1000000.0) as u32,
                denom: 1000000,
            },
        ]),
    };
    writer.push_field(&lat_field);

    let lon_deg = longitude.abs().floor();
    let lon_min = (longitude.abs() - lon_deg) * 60.0;
    let lon_min_whole = lon_min.floor();
    let lon_sec = (lon_min - lon_min_whole) * 60.0;

    let lon_ref = if longitude >= 0.0 { "E" } else { "W" };
    let lon_ref_field = Field {
        tag: Tag::GPSLongitudeRef,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![lon_ref.as_bytes().to_vec()]),
    };
    writer.push_field(&lon_ref_field);

    let lon_field = Field {
        tag: Tag::GPSLongitude,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![
            Rational {
                num: lon_deg as u32,
                denom: 1,
            },
            Rational {
                num: lon_min_whole as u32,
                denom: 1,
            },
            Rational {
                num: (lon_sec * 1000000.0) as u32,
                denom: 1000000,
            },
        ]),
    };
    writer.push_field(&lon_field);

    let alt_field = Field {
        tag: Tag::GPSAltitude,
        ifd_num: In::PRIMARY,
        value: Value::Rational(vec![Rational {
            num: (altitude.abs() * 1000.0) as u32,
            denom: 1000,
        }]),
    };
    writer.push_field(&alt_field);

    let alt_ref_field = Field {
        tag: Tag::GPSAltitudeRef,
        ifd_num: In::PRIMARY,
        value: Value::Byte(vec![if altitude >= 0.0 { 0 } else { 1 }]),
    };
    writer.push_field(&alt_ref_field);

    let datetime_str = datetime.format("%Y:%m:%d %H:%M:%S").to_string();

    let datetime_field = Field {
        tag: Tag::DateTime,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![datetime_str.as_bytes().to_vec()]),
    };
    writer.push_field(&datetime_field);

    let datetime_orig_field = Field {
        tag: Tag::DateTimeOriginal,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![datetime_str.as_bytes().to_vec()]),
    };
    writer.push_field(&datetime_orig_field);

    let datetime_dig_field = Field {
        tag: Tag::DateTimeDigitized,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![datetime_str.as_bytes().to_vec()]),
    };
    writer.push_field(&datetime_dig_field);

    let mut tiff_buf = Cursor::new(Vec::new());
    writer.write(&mut tiff_buf, false)?;
    let tiff_data = tiff_buf.into_inner();

    let mut buf = Vec::new();
    buf.extend_from_slice(b"Exif\0\0");
    buf.extend_from_slice(&tiff_data);

    Ok(buf)
}

fn insert_exif(output_data: &mut Vec<u8>, exif_buf: &[u8]) {
    output_data.push(0xFF);
    output_data.push(0xE1);
    let length = exif_buf.len() + 2;
    output_data.push((length >> 8) as u8);
    output_data.push(length as u8);
    output_data.extend_from_slice(exif_buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::fs;

    #[test]
    fn test_update_png_metadata() {
        let test_png = "test_input.png";
        let output_png = "test_output.png";

        let width = 100u32;
        let height = 100u32;
        let file = fs::File::create(test_png).unwrap();
        let w = BufWriter::new(file);
        let mut encoder = Encoder::new(w, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data = vec![0u8; (width * height * 3) as usize];
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();

        let datetime = Utc.with_ymd_and_hms(2024, 1, 15, 10, 30, 0).unwrap();
        let result = update_png_metadata(
            test_png,
            Some(output_png),
            40.7128,
            -74.0060,
            10.5,
            datetime,
        );

        assert!(result.is_ok());
        assert!(fs::metadata(output_png).is_ok());

        fs::remove_file(test_png).ok();
        fs::remove_file(output_png).ok();
    }

    #[test]
    fn test_update_jpeg_metadata_no_existing_exif() {
        let test_jpeg = "test_input.jpg";
        let output_jpeg = "test_output.jpg";

        let mut jpeg_data = Vec::new();
        jpeg_data.extend_from_slice(&[0xFF, 0xD8]);
        jpeg_data.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        jpeg_data.extend_from_slice(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00");
        jpeg_data.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        jpeg_data.extend_from_slice(&[0xFF, 0xD9]);

        fs::write(test_jpeg, &jpeg_data).unwrap();

        let datetime = Utc.with_ymd_and_hms(2024, 1, 15, 10, 30, 0).unwrap();
        let result = update_jpeg_metadata(
            test_jpeg,
            Some(output_jpeg),
            40.7128,
            -74.0060,
            10.5,
            datetime,
        );

        assert!(result.is_ok());
        assert!(fs::metadata(output_jpeg).is_ok());

        fs::remove_file(test_jpeg).ok();
        fs::remove_file(output_jpeg).ok();
    }

    #[test]
    fn test_create_exif_data() {
        let datetime = Utc.with_ymd_and_hms(2024, 1, 15, 10, 30, 0).unwrap();
        let result = create_exif_data(40.7128, -74.0060, 10.5, datetime);

        assert!(result.is_ok());
        let exif_buf = result.unwrap();
        assert!(exif_buf.len() > 0);
        assert!(exif_buf.starts_with(b"Exif\0\0"));
    }

    #[test]
    fn test_insert_exif() {
        let mut output = Vec::new();
        let exif_data = b"Exif\0\0test_data";

        insert_exif(&mut output, exif_data);

        assert_eq!(output[0], 0xFF);
        assert_eq!(output[1], 0xE1);
        let length = ((output[2] as u16) << 8) | (output[3] as u16);
        assert_eq!(length as usize, exif_data.len() + 2);
        assert_eq!(&output[4..], exif_data);
    }
}
