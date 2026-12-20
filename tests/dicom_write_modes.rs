//! dicomwrite compression modes, encapsulated transfer syntaxes, CT/MR IODs,
//! UseMetadataBitDepths, and MultiframeSingleFile.
//! Reference sources: DICOM PS3.3 (CT/MR/SC IOD modules), PS3.5 (A.4
//! encapsulated pixel data, Annex G RLE), ITU-T T.81 Annex H (JPEG Lossless
//! Process 14 SV1), ISO/IEC 15444-1 (JPEG 2000 Part 1), and independent
//! verification via pydicom 3.0.2 (`tool/refs/image/b03_dicomwrite.py`).
use matrust::Engine;

fn folder(path: &std::path::Path) -> Engine {
    let mut e = Engine::default();
    e.set_file_directory(path).unwrap();
    e
}

fn text(e: &Engine, name: &str) -> String {
    match e.array(name).unwrap() {
        matrust::Array::Character(c) => c
            .to_utf8(&std::sync::atomic::AtomicBool::new(false))
            .unwrap(),
        a => panic!("expected character, got {}", a.class()),
    }
}

fn logical(e: &Engine, name: &str) -> bool {
    e.array(name).unwrap().scalar(0, 0).unwrap() == matrust::Scalar::Logical(true)
}

fn real(e: &Engine, name: &str) -> f64 {
    e.array(name)
        .unwrap()
        .scalar(0, 0)
        .unwrap()
        .into_real()
        .unwrap()
}

/// Byte-level check of PS3.5 A.4 encapsulated PixelData:
/// `(7FE0,0010) OB 00 00 FFFFFFFF`, Basic Offset Table with `frames` u32 LE
/// entries starting at 0, `frames` fragment items, and `(FFFE,E0DD) 00000000`.
fn assert_encapsulated_structure(bytes: &[u8], frames: usize) {
    let needle: [u8; 12] = [
        0xE0, 0x7F, 0x10, 0x00, b'O', b'B', 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
    ];
    let pos = bytes
        .windows(needle.len())
        .rposition(|w| w == needle)
        .expect("missing encapsulated OB PixelData header");
    let mut p = pos + 12;

    // Basic Offset Table item (FFFE,E000)
    assert_eq!(&bytes[p..p + 4], &[0xFE, 0xFF, 0x00, 0xE0], "BOT tag");
    let bot_len = u32::from_le_bytes(bytes[p + 4..p + 8].try_into().unwrap()) as usize;
    assert_eq!(bot_len, frames * 4, "BOT length must be 4*frames");
    p += 8;
    let mut bot_offsets = Vec::with_capacity(frames);
    for _ in 0..frames {
        bot_offsets.push(u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap()) as usize);
        p += 4;
    }
    assert_eq!(bot_offsets[0], 0, "first BOT offset must be 0");

    let frag_base = p;
    for (i, &want_off) in bot_offsets.iter().enumerate() {
        assert_eq!(p - frag_base, want_off, "BOT offset mismatch at frame {i}");
        assert_eq!(
            &bytes[p..p + 4],
            &[0xFE, 0xFF, 0x00, 0xE0],
            "fragment item tag at frame {i}"
        );
        let flen = u32::from_le_bytes(bytes[p + 4..p + 8].try_into().unwrap()) as usize;
        assert!(
            flen > 0 && flen.is_multiple_of(2),
            "fragment {i} must be nonempty even length"
        );
        p += 8 + flen;
    }

    // Sequence Delimitation Item (FFFE,E0DD) length 0
    assert_eq!(
        &bytes[p..p + 8],
        &[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0],
        "Sequence Delimitation Item"
    );
}

/// Reference: DICOM PS3.5 A.4, Annex G (RLE), ITU-T T.81 Annex H (JPEG Lossless
/// SV1 / Process 14), ISO/IEC 15444-1 (JPEG 2000 reversible); verified with pydicom 3.0.2.
#[test]
fn compression_modes_lossless_roundtrip_and_encapsulation() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = folder(dir.path());
    let images = [
        ("u8g", "uint8(reshape(mod((0:255)*7,256),16,16))"),
        (
            "u16g",
            "uint16(reshape([0 65535 mod((2:255)*257,65536)],16,16))",
        ),
        (
            "i16g",
            "int16(reshape([-32768 32767 mod((2:255)*257,65536)-32768],16,16))",
        ),
        ("u8rgb", "uint8(reshape(mod((0:767)*13,256),16,16,3))"),
        ("u16rgb", "uint16(reshape(mod((0:767)*97,65536),16,16,3))"),
    ];
    let modes = [
        (
            "none",
            "'CompressionMode','None'",
            "1.2.840.10008.1.2.1",
            false,
        ),
        (
            "rle",
            "'CompressionMode','RLE'",
            "1.2.840.10008.1.2.5",
            true,
        ),
        (
            "rle_ts",
            "'TransferSyntax','1.2.840.10008.1.2.5'",
            "1.2.840.10008.1.2.5",
            true,
        ),
        (
            "jll",
            "'CompressionMode','JPEG lossless'",
            "1.2.840.10008.1.2.4.70",
            true,
        ),
        (
            "jll_p14",
            "'TransferSyntax','1.2.840.10008.1.2.4.57'",
            "1.2.840.10008.1.2.4.57",
            true,
        ),
        (
            "j2k_ll",
            "'CompressionMode','JPEG2000 lossless'",
            "1.2.840.10008.1.2.4.90",
            true,
        ),
        (
            "j2k_ll_ts",
            "'TransferSyntax','1.2.840.10008.1.2.4.90'",
            "1.2.840.10008.1.2.4.90",
            true,
        ),
    ];

    for (img_name, expr) in images {
        e.execute(&format!("X={expr};")).unwrap();
        for (mode_name, opt, want_uid, encapsulated) in modes {
            // openjp2 0.7.2 encoder requires unsigned samples; signed JPEG 2000 is rejected explicitly.
            if img_name == "i16g" && mode_name.starts_with("j2k") {
                continue;
            }
            let file = format!("{img_name}_{mode_name}.dcm");
            e.execute(&format!(
                "dicomwrite(X,'{file}',{opt}); I=dicominfo('{file}'); Y=dicomread('{file}'); ts=I.TransferSyntaxUID; same=isequal(X,Y)&&strcmp(class(X),class(Y))&&isequal(size(X),size(Y));"
            ))
            .unwrap_or_else(|err| panic!("{file}: {err}"));
            assert_eq!(text(&e, "ts"), want_uid, "{file}");
            assert!(logical(&e, "same"), "{file}: lossless round-trip mismatch");
            if encapsulated {
                let bytes = std::fs::read(dir.path().join(&file)).unwrap();
                assert_encapsulated_structure(&bytes, 1);
            }
        }
    }
}

/// Reference: DICOM PS3.5 A.4.1 (JPEG Baseline Process 1), ISO/IEC 15444-1
/// (JPEG 2000 irreversible 9-7); verified with pydicom 3.0.2.
#[test]
fn compression_modes_lossy_error_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = folder(dir.path());
    // Smooth 32x32 synthetic gradients so lossy error bounds are tight and deterministic.
    e.execute(
        "[C,R]=meshgrid(0:31,0:31); G8=uint8(round(4*R+3*C+16)); G16=uint16(round(1000*R+800*C+500)); RGB8=cat(3,G8,uint8(255-G8),uint8(round(4*C+32)));",
    )
    .unwrap();

    // JPEG2000 lossy: uint8 gray, uint16 gray, uint8 RGB (always available via openjp2).
    for (var, max_err) in [("G8", 12.0), ("G16", 600.0), ("RGB8", 15.0)] {
        let file = format!("j2k_lossy_{var}.dcm");
        e.execute(&format!(
            "dicomwrite({var},'{file}','CompressionMode','JPEG2000 lossy'); I=dicominfo('{file}'); Y=dicomread('{file}'); ts=I.TransferSyntaxUID; lossy=I.LossyImageCompression; err=max(abs(double({var}(:))-double(Y(:)))); same_cls=strcmp(class({var}),class(Y))&&isequal(size({var}),size(Y));"
        ))
        .unwrap_or_else(|err| panic!("{file}: {err}"));
        assert_eq!(text(&e, "ts"), "1.2.840.10008.1.2.4.91", "{file}");
        assert_eq!(text(&e, "lossy"), "01", "{file}");
        assert!(logical(&e, "same_cls"), "{file}");
        assert!(
            real(&e, "err") <= max_err,
            "{file}: err={}",
            real(&e, "err")
        );
        let bytes = std::fs::read(dir.path().join(&file)).unwrap();
        assert_encapsulated_structure(&bytes, 1);
    }

    // JPEG Baseline lossy (requires plot-export feature for image crate's JpegEncoder).
    #[cfg(feature = "plot-export")]
    {
        for (var, want_photo, max_err) in
            [("G8", "MONOCHROME2", 12.0), ("RGB8", "YBR_FULL_422", 20.0)]
        {
            let file = format!("jpeg_lossy_{var}.dcm");
            e.execute(&format!(
                "dicomwrite({var},'{file}','CompressionMode','JPEG lossy'); I=dicominfo('{file}'); Y=dicomread('{file}'); ts=I.TransferSyntaxUID; photo=I.PhotometricInterpretation; lossy=I.LossyImageCompression; err=max(abs(double({var}(:))-double(Y(:)))); same_cls=strcmp(class({var}),class(Y))&&isequal(size({var}),size(Y));"
            ))
            .unwrap_or_else(|err| panic!("{file}: {err}"));
            assert_eq!(text(&e, "ts"), "1.2.840.10008.1.2.4.50", "{file}");
            assert_eq!(text(&e, "photo"), want_photo, "{file}");
            assert_eq!(text(&e, "lossy"), "01", "{file}");
            assert!(logical(&e, "same_cls"), "{file}");
            assert!(
                real(&e, "err") <= max_err,
                "{file}: err={}",
                real(&e, "err")
            );
            let bytes = std::fs::read(dir.path().join(&file)).unwrap();
            assert_encapsulated_structure(&bytes, 1);
        }
    }
}

/// Reference: DICOM PS3.5 A.4 Basic Offset Table & MathWorks `dicomwrite`
/// `MultiframeSingleFile` contract; verified with pydicom 3.0.2.
#[test]
fn multiframe_encapsulated_and_split_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = folder(dir.path());
    e.execute(
        "FG=uint8(reshape(mod((0:767)*11,256),16,16,1,3)); FRGB=uint8(reshape(mod((0:1535)*5,256),16,16,3,2));",
    )
    .unwrap();

    for (mode, lossless) in [
        ("RLE", true),
        ("JPEG lossless", true),
        ("JPEG2000 lossless", true),
        ("JPEG2000 lossy", false),
        #[cfg(feature = "plot-export")]
        ("JPEG lossy", false),
    ] {
        for (var, frames) in [("FG", 3usize), ("FRGB", 2usize)] {
            let stem = format!("mf_{var}_{}", mode.replace(' ', "_"));
            let file = format!("{stem}.dcm");
            e.execute(&format!(
                "dicomwrite({var},'{file}','CompressionMode','{mode}'); I=dicominfo('{file}'); Y=dicomread('{file}'); nf=double(I.NumberOfFrames); same_sz=isequal(size({var}),size(Y))&&strcmp(class({var}),class(Y)); exact=isequal({var},Y);"
            ))
            .unwrap_or_else(|err| panic!("{file}: {err}"));
            assert_eq!(real(&e, "nf"), frames as f64, "{file}");
            assert!(logical(&e, "same_sz"), "{file}");
            if lossless {
                assert!(logical(&e, "exact"), "{file}: multiframe lossless mismatch");
            }
            let bytes = std::fs::read(dir.path().join(&file)).unwrap();
            assert_encapsulated_structure(&bytes, frames);
        }
    }

    // MultiframeSingleFile = false splits into one file per frame sharing Study/Series UIDs.
    e.execute("dicomwrite(FG,'split.dcm','MultiframeSingleFile',false);")
        .unwrap();
    let mut sops = std::collections::BTreeSet::new();
    let mut studies = std::collections::BTreeSet::new();
    let mut series = std::collections::BTreeSet::new();
    for k in 1..=3 {
        let name = format!("split_{k}.dcm");
        assert!(dir.path().join(&name).exists(), "missing {name}");
        e.execute(&format!(
            "I=dicominfo('{name}'); Y=dicomread('{name}'); sop=I.SOPInstanceUID; st=I.StudyInstanceUID; sr=I.SeriesInstanceUID; inst=double(I.InstanceNumber); has_nf=isfield(I,'NumberOfFrames'); ok=isequal(Y,FG(:,:,1,{k}));"
        ))
        .unwrap();
        assert!(!logical(&e, "has_nf"), "{name} should be single-frame");
        assert_eq!(real(&e, "inst"), k as f64, "{name} InstanceNumber");
        assert!(logical(&e, "ok"), "{name} pixels");
        sops.insert(text(&e, "sop"));
        studies.insert(text(&e, "st"));
        series.insert(text(&e, "sr"));
    }
    assert_eq!(
        sops.len(),
        3,
        "each split frame needs a distinct SOPInstanceUID"
    );
    assert_eq!(studies.len(), 1, "split frames share StudyInstanceUID");
    assert_eq!(series.len(), 1, "split frames share SeriesInstanceUID");
}

/// Reference: DICOM PS3.3 A.3.3 (CT Image IOD) and A.4.3 (MR Image IOD);
/// verified with pydicom 3.0.2 (`tool/refs/image/b03_dicomwrite.py`).
#[test]
fn create_mode_ct_and_mr_iods() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = folder(dir.path());
    e.execute("X=int16(reshape(-1000:100:500,4,4));").unwrap();

    // CT Image Storage via ObjectType with auto-filled required Type 1/2 attributes.
    e.execute(
        "dicomwrite(X,'ct_auto.dcm','ObjectType','CT Image Storage'); I=dicominfo('ct_auto.dcm'); Y=dicomread('ct_auto.dcm'); ok=isequal(X,Y)&&strcmp(I.SOPClassUID,'1.2.840.10008.5.1.4.1.1.2')&&strcmp(I.Modality,'CT')&&strcmp(I.ImageType,'ORIGINAL\\PRIMARY\\AXIAL')&&I.RescaleIntercept==0&&I.RescaleSlope==1&&isequal(I.PixelSpacing,[1;1])&&isequal(I.ImagePositionPatient,[0;0;0])&&isequal(I.ImageOrientationPatient,[1;0;0;0;1;0])&&isfield(I,'FrameOfReferenceUID')&&isfield(I,'KVP')&&isfield(I,'SliceThickness')&&isfield(I,'Manufacturer')&&isfield(I,'PositionReferenceIndicator');",
    )
    .unwrap();
    assert!(logical(&e, "ok"), "CT auto-filled IOD attributes");

    // CT Image Storage via SOPClassUID with custom numeric/text attributes.
    e.execute(
        "M=struct('PixelSpacing',[0.5 0.5],'ImagePositionPatient',[10 -20 30],'ImageOrientationPatient',[1 0 0 0 1 0],'RescaleIntercept',-1024,'RescaleSlope',1,'KVP',120,'SliceThickness',2.5,'Manufacturer','MatRustTest'); dicomwrite(X,'ct_custom.dcm',M,'SOPClassUID','1.2.840.10008.5.1.4.1.1.2'); I=dicominfo('ct_custom.dcm'); ok=strcmp(I.SOPClassUID,'1.2.840.10008.5.1.4.1.1.2')&&strcmp(I.Modality,'CT')&&isequal(I.PixelSpacing,[0.5;0.5])&&isequal(I.ImagePositionPatient,[10;-20;30])&&I.RescaleIntercept==-1024&&I.KVP==120&&I.SliceThickness==2.5&&strcmp(I.Manufacturer,'MatRustTest');",
    )
    .unwrap();
    assert!(logical(&e, "ok"), "CT custom IOD attributes");

    // MR Image Storage via ObjectType with auto-filled required Type 1/2 attributes.
    e.execute(
        "dicomwrite(uint16(reshape(0:15,4,4)),'mr_auto.dcm','ObjectType','MR Image Storage'); I=dicominfo('mr_auto.dcm'); ok=strcmp(I.SOPClassUID,'1.2.840.10008.5.1.4.1.1.4')&&strcmp(I.Modality,'MR')&&strcmp(I.ImageType,'ORIGINAL\\PRIMARY\\M')&&strcmp(I.ScanningSequence,'SE')&&strcmp(I.SequenceVariant,'NONE')&&isfield(I,'FrameOfReferenceUID')&&isfield(I,'EchoTime')&&isfield(I,'RepetitionTime')&&isfield(I,'EchoTrainLength')&&isfield(I,'ScanOptions')&&isfield(I,'MRAcquisitionType');",
    )
    .unwrap();
    assert!(logical(&e, "ok"), "MR auto-filled IOD attributes");

    // MR Image Storage via metadata SOPClassUID with custom MR attributes.
    e.execute(
        "M=struct('SOPClassUID','1.2.840.10008.5.1.4.1.1.4','ScanningSequence','GR','SequenceVariant','SP','RepetitionTime',400,'EchoTime',12,'EchoTrainLength',4,'FlipAngle',30); dicomwrite(uint16(reshape(0:15,4,4)),'mr_custom.dcm',M); I=dicominfo('mr_custom.dcm'); ok=strcmp(I.SOPClassUID,'1.2.840.10008.5.1.4.1.1.4')&&strcmp(I.Modality,'MR')&&strcmp(I.ScanningSequence,'GR')&&strcmp(I.SequenceVariant,'SP')&&I.RepetitionTime==400&&I.EchoTime==12&&I.EchoTrainLength==4&&I.FlipAngle==30;",
    )
    .unwrap();
    assert!(logical(&e, "ok"), "MR custom IOD attributes");
}

/// Reference: MathWorks `dicomwrite` `UseMetadataBitDepths` and validation contracts.
#[test]
fn use_metadata_bit_depths_and_validation_errors() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = folder(dir.path());
    e.execute("X12=uint16(reshape(mod((0:63)*61,4096),8,8)); M12=struct('BitsAllocated',16,'BitsStored',12,'HighBit',11);")
        .unwrap();

    for mode in ["None", "RLE", "JPEG lossless", "JPEG2000 lossless"] {
        let file = format!("bits12_{}.dcm", mode.replace(' ', "_"));
        e.execute(&format!(
            "dicomwrite(X12,'{file}',M12,'UseMetadataBitDepths',true,'CompressionMode','{mode}'); I=dicominfo('{file}'); Y=dicomread('{file}'); ok=I.BitsAllocated==16&&I.BitsStored==12&&I.HighBit==11&&isequal(X12,Y);"
        ))
        .unwrap_or_else(|err| panic!("{file}: {err}"));
        assert!(logical(&e, "ok"), "{file}");
    }

    for (cmd, needle) in [
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm','CompressionMode','JPEG lossy')",
            "requires unsigned 8-bit",
        ),
        (
            "dicomwrite(int8(ones(4,4)),'bad.dcm','CompressionMode','JPEG lossy')",
            "requires unsigned 8-bit",
        ),
        (
            "dicomwrite(int16(ones(4,4)),'bad.dcm','TransferSyntax','1.2.840.10008.1.2.4.50')",
            "requires unsigned 8-bit",
        ),
        (
            "dicomwrite(int16([-10 20; 30 -40]),'bad.dcm','CompressionMode','JPEG2000 lossless')",
            "signed pixels",
        ),
        (
            "dicomwrite(uint8(ones(4,4,3)),'bad.dcm','ObjectType','CT Image Storage')",
            "requires grayscale",
        ),
        (
            "dicomwrite(uint8(ones(4,4,3)),'bad.dcm','ObjectType','MR Image Storage')",
            "requires grayscale",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('Modality','MR'),'ObjectType','CT Image Storage')",
            "Modality must be 'CT'",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('Modality','CT'),'ObjectType','MR Image Storage')",
            "Modality must be 'MR'",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm','ObjectType','CT Image Storage','SOPClassUID','1.2.840.10008.5.1.4.1.1.4')",
            "disagree",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('SOPClassUID','1.2.840.10008.5.1.4.1.1.4'),'ObjectType','CT Image Storage')",
            "contradicts",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('PixelSpacing',1),'ObjectType','CT Image Storage')",
            "exactly 2",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('ImagePositionPatient',[1 2]),'ObjectType','CT Image Storage')",
            "exactly 3",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('ImageType','SINGLE'),'ObjectType','CT Image Storage')",
            "ImageType",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('BitsStored',20),'UseMetadataBitDepths',true)",
            "BitsStored",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('BitsAllocated',8),'UseMetadataBitDepths',true)",
            "BitsAllocated",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('BitsStored',12,'HighBit',5),'UseMetadataBitDepths',true)",
            "HighBit",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('BitsStored',12,'HighBit',15),'UseMetadataBitDepths',true)",
            "BitsStored - 1",
        ),
        (
            "dicomwrite(uint16(ones(4,4)),'bad.dcm',struct('BitsStored',12,'HighBit',12),'UseMetadataBitDepths',true)",
            "BitsStored - 1",
        ),
        (
            "dicomwrite(uint8(ones(4,4)),'bad.dcm','CompressionMode','deflate')",
            "CompressionMode 'deflate' is not supported",
        ),
        (
            "dicomwrite(uint8(ones(4,4)),'bad.dcm','ObjectType','CR Image Storage')",
            "ObjectType 'CR Image Storage' is not supported",
        ),
    ] {
        let err = e.execute(cmd).unwrap_err();
        assert!(err.contains(needle), "{cmd}: {err}");
        assert!(!dir.path().join("bad.dcm").exists(), "{cmd}");
    }
}

#[test]
fn compressed_dicomwrite_admits_per_frame_overhead_before_allocation() {
    let dir = tempfile::tempdir().unwrap();
    let mut limits = matrust::engine::Limits::browser();
    limits.memory_bytes = 512 * 1024;
    let mut e = Engine::with_limits(limits);
    e.set_file_directory(dir.path()).unwrap();
    // 5000 1x1 uint8 frames = 5 KiB raw pixels, but per-frame RLE headers,
    // fragment descriptors, BOT and serialization peak exceed 512 KiB.
    let err = e
        .execute("dicomwrite(zeros(1,1,1,5000,'uint8'),'rle_many.dcm','CompressionMode','RLE')")
        .unwrap_err();
    assert!(
        err.contains("memory budget"),
        "expected memory budget error for many-frame compressed dicomwrite, got: {err}"
    );
    assert!(!dir.path().join("rle_many.dcm").exists());
}

/// Export representative compressed and CT/MR files for independent pydicom 3.0.2
/// verification (`tool/refs/image/b03_dicomwrite.py`).
#[test]
#[ignore = "export files for independent pydicom 3.0.2 verification"]
fn export_modes_for_pydicom() {
    let out = std::env::var("DICOM_MODES_OUT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/dicom/write_modes")
        });
    std::fs::create_dir_all(&out).unwrap();
    let mut e = folder(&out);
    e.execute(
        "[C,R]=meshgrid(0:31,0:31); G8=uint8(round(4*R+3*C+16)); G16=uint16(round(1000*R+800*C+500)); I16=int16(round(100*R-80*C-500)); RGB8=cat(3,G8,uint8(255-G8),uint8(round(4*C+32))); FG8=cat(4,G8,uint8(255-G8),uint8(mod(double(G8)+40,256)));",
    )
    .unwrap();
    for (name, cmd) in [
        (
            "rle_u8.dcm",
            "dicomwrite(G8,'rle_u8.dcm','CompressionMode','RLE');",
        ),
        (
            "rle_u16.dcm",
            "dicomwrite(G16,'rle_u16.dcm','CompressionMode','RLE');",
        ),
        (
            "rle_rgb8.dcm",
            "dicomwrite(RGB8,'rle_rgb8.dcm','CompressionMode','RLE');",
        ),
        (
            "rle_mf.dcm",
            "dicomwrite(FG8,'rle_mf.dcm','CompressionMode','RLE');",
        ),
        (
            "jll_u8.dcm",
            "dicomwrite(G8,'jll_u8.dcm','CompressionMode','JPEG lossless');",
        ),
        (
            "jll_u16.dcm",
            "dicomwrite(G16,'jll_u16.dcm','CompressionMode','JPEG lossless');",
        ),
        (
            "jll_rgb8.dcm",
            "dicomwrite(RGB8,'jll_rgb8.dcm','CompressionMode','JPEG lossless');",
        ),
        (
            "jll_mf.dcm",
            "dicomwrite(FG8,'jll_mf.dcm','CompressionMode','JPEG lossless');",
        ),
        (
            "j2k_ll_u8.dcm",
            "dicomwrite(G8,'j2k_ll_u8.dcm','CompressionMode','JPEG2000 lossless');",
        ),
        (
            "j2k_ll_u16.dcm",
            "dicomwrite(G16,'j2k_ll_u16.dcm','CompressionMode','JPEG2000 lossless');",
        ),
        (
            "j2k_ll_rgb8.dcm",
            "dicomwrite(RGB8,'j2k_ll_rgb8.dcm','CompressionMode','JPEG2000 lossless');",
        ),
        (
            "j2k_lossy_u8.dcm",
            "dicomwrite(G8,'j2k_lossy_u8.dcm','CompressionMode','JPEG2000 lossy');",
        ),
        (
            "j2k_lossy_u16.dcm",
            "dicomwrite(G16,'j2k_lossy_u16.dcm','CompressionMode','JPEG2000 lossy');",
        ),
        (
            "j2k_lossy_rgb8.dcm",
            "dicomwrite(RGB8,'j2k_lossy_rgb8.dcm','CompressionMode','JPEG2000 lossy');",
        ),
        #[cfg(feature = "plot-export")]
        (
            "jpeg_lossy_u8.dcm",
            "dicomwrite(G8,'jpeg_lossy_u8.dcm','CompressionMode','JPEG lossy');",
        ),
        #[cfg(feature = "plot-export")]
        (
            "jpeg_lossy_rgb8.dcm",
            "dicomwrite(RGB8,'jpeg_lossy_rgb8.dcm','CompressionMode','JPEG lossy');",
        ),
        (
            "ct_auto.dcm",
            "dicomwrite(I16,'ct_auto.dcm','ObjectType','CT Image Storage');",
        ),
        (
            "mr_auto.dcm",
            "dicomwrite(G16,'mr_auto.dcm','ObjectType','MR Image Storage');",
        ),
    ] {
        e.execute(cmd).unwrap_or_else(|err| panic!("{name}: {err}"));
    }
}
