use super::*;

struct Releases([VerifiedPair; 2]);

fn image_pair(digit: u8) -> VerifiedPair {
    let (version, tray) = test_image::image(true, digit);
    let (_, cli) = test_image::image(false, digit);
    VerifiedPair::fixture(version, &tray, &cli)
}

fn metadata(pair: &VerifiedPair) -> Offer {
    Offer::fixture_files(pair.version(), pair.file(0).0, pair.file(1).0)
}

impl Feed for Releases {
    fn check(&self, installed: Version, _: i64, _: &AtomicBool) -> Result<Option<Offer>, ReleaseError> {
        let latest = &self.0[1];
        Ok((latest.version() > installed).then(|| metadata(latest)))
    }

    fn originals(&self, _: &Offer, installed: Version, _: i64, _: &AtomicBool) -> Result<Offer, ReleaseError> {
        self.0
            .iter()
            .find(|pair| pair.version() == installed)
            .map(metadata)
            .ok_or_else(|| ReleaseError { message: format!("no fixture release for {installed}"), retry_at: None })
    }

    fn fetch(&self, offer: &Offer, _: i64, _: &AtomicBool) -> Result<VerifiedPair, ReleaseError> {
        let latest = &self.0[1];
        assert!(latest.matches(offer), "only the latest fixture release is offered for installation");
        Ok(VerifiedPair::fixture(latest.version(), latest.file(0).0, latest.file(1).0))
    }
}

#[test]
fn issue_11_completes_update_in_synced_replica() {
    let w = World::new();
    let [old, latest] = [image_pair(1), image_pair(2)];
    let [tray, cli, orphan, neighbor] = ["tiny-skill-sync.exe", "tss.exe", ".tss-update-tray.old", "keep-me.exe"].map(|name| w.bin.join(name));
    let [new_tray, new_cli] = [latest.file(0).0, latest.file(1).0].map(<[u8]>::to_vec);

    // The second PC has a synced tray and its old backup, but still has its older CLI and no receipt.
    for (path, bytes) in [(&tray, new_tray.as_slice()), (&cli, old.file(1).0), (&orphan, old.file(0).0), (&neighbor, b"unrelated user file")] {
        fs::write(path, bytes).unwrap();
    }
    let mut worker = Updates {
        feed: Box::new(Releases([old, latest])),
        files: Box::new(Disk),
        pending: None,
        transactions: Transactions::default(),
        clock: None,
        generation: 0,
        isolated: false,
        restart: None,
    };
    worker
        .run(&w.loc(), Request::Manual(Action::Install), UpdatePrefs::default(), 1, &AtomicBool::new(false), &|| Ok(()))
        .unwrap_or_else(|why| panic!("App update failed: {why}"));
    assert_eq!(fs::read(tray).unwrap(), new_tray);
    assert_eq!(fs::read(cli).unwrap(), new_cli);
    assert_eq!(fs::read(neighbor).unwrap(), b"unrelated user file");
}
