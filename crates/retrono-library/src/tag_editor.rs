use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};
use retrono_core::{CoreError, CoreResult, TrackTagEdit};
use std::path::{Path, PathBuf};

/// Verifies that `edit_path` canonicalizes to the exact canonical DB track path
/// and resides within at least one canonicalized configured storage root.
pub fn validate_tag_edit_path(
    edit_path: &Path,
    expected_db_path: &Path,
    storage_roots: &[PathBuf],
) -> CoreResult<PathBuf> {
    let canon_expected = std::fs::canonicalize(expected_db_path).map_err(|e| {
        CoreError::Unsupported(format!(
            "cannot resolve track path '{}': {e}",
            expected_db_path.display()
        ))
    })?;
    let canon_edit = std::fs::canonicalize(edit_path).map_err(|e| {
        CoreError::Unsupported(format!(
            "cannot resolve tag edit path '{}': {e}",
            edit_path.display()
        ))
    })?;
    if canon_edit != canon_expected {
        return Err(CoreError::Unsupported(
            "tag edit path does not match the database track path".into(),
        ));
    }
    let in_root = storage_roots.iter().any(|r| {
        std::fs::canonicalize(r).is_ok_and(|canon_root| canon_edit.starts_with(&canon_root))
    });
    if !in_root {
        return Err(CoreError::Unsupported(
            "tag edit path is outside configured storage roots".into(),
        ));
    }
    if !std::fs::metadata(&canon_edit).is_ok_and(|m| m.is_file()) {
        return Err(CoreError::Unsupported(
            "tag edit target is not a regular file".into(),
        ));
    }
    Ok(canon_edit)
}

/// Validates `edit.path` against the authoritative DB path and configured storage roots
/// before writing tags to disk.
pub fn write_tags_to_file_checked(
    edit: &TrackTagEdit,
    expected_db_path: &Path,
    storage_roots: &[PathBuf],
) -> CoreResult<()> {
    let canon_path = validate_tag_edit_path(&edit.path, expected_db_path, storage_roots)?;
    let mut checked = edit.clone();
    checked.path = canon_path;
    write_tags_to_file(&checked)
}

pub fn write_tags_to_file(edit: &TrackTagEdit) -> CoreResult<()> {
    let mut tagged = Probe::open(&edit.path)
        .map_err(|e| CoreError::Backend(format!("open audio file: {e}")))?
        .read()
        .map_err(|e| CoreError::Backend(format!("read audio tags: {e}")))?;

    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let Some(tag) = tagged.primary_tag_mut() else {
        return Err(CoreError::Backend("failed to create tag container".into()));
    };

    tag.set_title(edit.title.trim().to_string());
    tag.set_artist(edit.artist.trim().to_string());
    tag.set_album(edit.album.trim().to_string());
    if let Some(genre) = edit.genre.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        tag.set_genre(genre.to_string());
    } else {
        tag.remove_genre();
    }
    if let Some(y) = edit.year.filter(|&y| y > 0 && y < 3000) {
        tag.set_date(lofty::tag::items::Timestamp {
            year: y as u16,
            month: None,
            day: None,
            hour: None,
            minute: None,
            second: None,
        });
    }
    if let Some(tn) = edit.track_no {
        tag.set_track(tn);
    }
    if let Some(dn) = edit.disc_no {
        tag.set_disk(dn);
    }
    let aa = edit.album_artist.trim();
    if !aa.is_empty() {
        tag.insert_text(ItemKey::AlbumArtist, aa.to_string());
    }
    if let Some(comp) = edit.composer.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        tag.insert_text(ItemKey::Composer, comp.to_string());
    }
    if let Some(lbl) = edit.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        tag.insert_text(ItemKey::Label, lbl.to_string());
    }

    tag.save_to_path(&edit.path, WriteOptions::default())
        .map_err(|e| CoreError::Backend(format!("save audio tags: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::file::TaggedFileExt;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_minimal_wav(path: &PathBuf) {
        let sr: u32 = 44_100;
        let ch: u16 = 2;
        let bits: u16 = 16;
        let frames: u32 = 441;
        let data_bytes = frames * ch as u32 * (bits as u32 / 8);
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&ch.to_le_bytes());
        buf.extend_from_slice(&sr.to_le_bytes());
        buf.extend_from_slice(&(sr * ch as u32 * (bits as u32 / 8)).to_le_bytes());
        buf.extend_from_slice(&(ch * (bits / 8)).to_le_bytes());
        buf.extend_from_slice(&bits.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        buf.resize(44 + data_bytes as usize, 0);
        std::fs::write(path, buf).unwrap();
    }

    #[test]
    fn write_tags_roundtrips_via_lofty() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("retrono_tag_edit_{nanos}.wav"));
        write_minimal_wav(&path);

        let edit = TrackTagEdit {
            track_id: 1,
            path: path.clone(),
            title: "Edited Title".into(),
            artist: "Edited Artist".into(),
            album_artist: "Edited Album Artist".into(),
            album: "Edited Album".into(),
            genre: Some("Jazz".into()),
            year: Some(1959),
            track_no: Some(3),
            disc_no: Some(1),
            composer: Some("Miles Davis".into()),
            label: Some("Columbia".into()),
            write_to_file: true,
        };
        write_tags_to_file(&edit).unwrap();

        let reread = Probe::open(&path).unwrap().read().unwrap();
        let tag = reread.primary_tag().expect("primary tag written");
        assert_eq!(tag.title().as_deref(), Some("Edited Title"));
        assert_eq!(tag.artist().as_deref(), Some("Edited Artist"));
        assert_eq!(tag.album().as_deref(), Some("Edited Album"));
        assert_eq!(tag.genre().as_deref(), Some("Jazz"));
        assert_eq!(tag.track(), Some(3));
        assert_eq!(tag.disk(), Some(1));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn validate_tag_edit_path_rejects_mismatch_and_outside_roots() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("retrono_tag_sec_{nanos}"));
        let root = base.join("music");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let track_a = root.join("a.wav");
        let track_b = root.join("b.wav");
        let outside_file = outside.join("c.wav");
        write_minimal_wav(&track_a);
        write_minimal_wav(&track_b);
        write_minimal_wav(&outside_file);

        // Exact match inside configured root succeeds.
        assert!(validate_tag_edit_path(&track_a, &track_a, &[root.clone()]).is_ok());

        // Mismatch between edit.path and expected DB path rejected.
        assert!(validate_tag_edit_path(&track_b, &track_a, &[root.clone()]).is_err());

        // File outside configured roots rejected even if matching expected DB path.
        assert!(validate_tag_edit_path(&outside_file, &outside_file, &[root.clone()]).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
