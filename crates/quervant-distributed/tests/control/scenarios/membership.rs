//! Real authenticated etcd: membership scenario.

use super::*;

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn node_incarnation_schema_and_tombstone_reconcile() {
    parent_watchdog("node_incarnation_schema_and_tombstone_reconcile", 180, async move {
        use control::fixture::RawSnapshot;
        use quervant_distributed::catalog::{IndexLifecycle, IndexMetadata};
        use quervant_distributed::control::ObservedReader;

        const E: &[u8] = b"/quervant/v1/control/nodes/0000000000000001/epoch";
        const V: &[u8] = b"/quervant/v1/control/nodes/0000000000000001/live";
        fn managed16(id: u64, version: u64, sha: &[u8; 32], reader: Option<(u64, u64)>) -> Vec<u8> {
            let mut body = Vec::new();
            body.extend_from_slice(&id.to_be_bytes());
            body.extend_from_slice(&version.to_be_bytes());
            body.extend_from_slice(sha);
            body.extend_from_slice(&16u32.to_be_bytes());
            body.extend_from_slice(&1u16.to_be_bytes());
            body.extend_from_slice(&1u64.to_be_bytes());
            body.push(1);
            for cost in [2u16, 3, 3, 4] { body.extend_from_slice(&cost.to_be_bytes()); }
            for shard in 0u32..16 {
                body.extend_from_slice(&shard.to_be_bytes());
                body.push(0);
                if let (0, Some((inc, rev))) = (shard, reader) {
                    body.push(1);
                    for field in [1, inc, rev] { body.extend_from_slice(&field.to_be_bytes()); }
                    body.push(1);
                } else { body.push(0); }
            }
            body
        }
        fn state_value(native: u64, seq: u64, managed: Option<Vec<u8>>) -> Vec<u8> {
            qctl_record(2, native, &state_body(seq, &[profile_body(1, 1, 1, 1, 0, 1)], managed))
        }
        fn state_delta(before: &RawSnapshot, after: &RawSnapshot, seq: u64, managed: Option<Vec<u8>>) {
            assert_raw_delta(before, after, &[(STATE_KEY.to_vec(), state_value(before.native_id, seq, managed), 0)], &[]);
        }
        async fn tick_exact(fixture: &mut ClusterFixture, coord: &mut Coordinator, seq: u64, managed: Option<Vec<u8>>) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Changed { term, state_revision }
                if term.get() == 1 && state_revision.get() == seq));
            state_delta(&before, &fixture.root().snapshot(b"/quervant/v1/").await, seq, managed);
        }
        async fn stable(fixture: &mut ClusterFixture, coord: &mut Coordinator) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Stable { term } if term.get() == 1));
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }
        async fn renew(fixture: &mut ClusterFixture, node: &mut NodeAgent) {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(node.tick().await.unwrap(), NodeTick::Renewed { incarnation } if incarnation.get() == 2));
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        }
        fn control_unchanged(before: &RawSnapshot, after: &RawSnapshot) {
            assert_eq!(before.native_id, after.native_id);
            let project = |image: &RawSnapshot| image.records.iter()
                .filter(|(key, _)| key.starts_with(b"/quervant/v1/control/"))
                .map(|(key, record)| (key.clone(), record.clone()))
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(project(before), project(after));
        }
        fn routes(metadata: &IndexMetadata, index: IndexId) {
            let cluster = ClusterId::from_bytes([0x21; 16]).unwrap();
            assert_eq!((metadata.cluster_id(), metadata.index_id()), (cluster, index));
            let routing = metadata.routing();
            assert_eq!((routing.shard_count(), routing.hash_tag(), routing.routing_version()), (16, 1, 1));
            for (key, expected) in [
                ("a", 10), ("abc", 10), ("quervant", 8), ("A", 9), (" a ", 12),
                ("\u{00e9}", 3), ("e\u{0301}", 2),
            ] {
                let shard = routing.route(metadata.cluster_id(), metadata.index_id(), &DocumentKey::new(key).unwrap());
                assert_eq!((shard.cluster(), shard.index(), shard.shard()), (cluster, index, expected));
            }
            let shard = routing.route(cluster, index, &DocumentKey::new("x".repeat(1024)).unwrap());
            assert_eq!((shard.cluster(), shard.index(), shard.shard()), (cluster, index, 0));
        }
        async fn register(fixture: &mut ClusterFixture, node: &mut NodeAgent, inc: u64, old: i64) -> i64 {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert!(matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == inc));
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            let lease = after.records.get(V).expect("new live").lease;
            assert!(lease > 0 && lease != old);
            assert_raw_delta(&before, &after, &[
                (E.to_vec(), qctl_record(4, before.native_id, &[1u64.to_be_bytes(), inc.to_be_bytes()].concat()), 0),
                (V.to_vec(), qctl_record(5, before.native_id, &live_body(1, inc, u64::try_from(lease).unwrap(), 1)), lease),
            ], &[]);
            lease
        }
        async fn report_pair(fixture: &mut ClusterFixture, node: &mut NodeAgent, index: IndexId,
            token: (AssignmentRevision, Incarnation), lease: i64, first_seq: u64, ready: (u64, [u8; 32])) {
            for (seq, phase, generation, digest, report) in [
                (first_seq, 1, 0, [0; 32], ReaderReport::Bootstrapping),
                (first_seq + 1, 2, ready.0, ready.1, ReaderReport::ReportedReady { generation: ready.0, manifest_digest: ready.1 }),
            ] {
                let before = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_eq!(node.report(ReportRequest::new(index, 0, token.0, token.1, report).unwrap()).await.unwrap(), ChangeOutcome::Changed);
                let after = fixture.root().snapshot(b"/quervant/v1/").await;
                assert_raw_delta(&before, &after, &[(V.to_vec(), qctl_record(5, before.native_id,
                    &live_report_body((1, token.1.get(), u64::try_from(lease).unwrap(), seq, 1),
                        (index.get(), 0, token.0.get(), phase, generation, digest))), lease)], &[]);
            }
        }

        let mut fixture = ClusterFixture::start().await;
        let index = bootstrap_d02(&fixture, 16).await;
        assert_eq!(index.get(), 1);
        bootstrap_control_or_panic(&fixture).await;
        let mut catalog = EtcdCatalog::open(fixture.config(&fixture.pki.catalog_writer)).await.unwrap();
        let catalog_view = catalog.view().await.unwrap();
        let receipt1 = catalog.get_receipt(&catalog_view, op(1)).await.unwrap().expect("op1 receipt");
        let schema1 = catalog.get_schema(&catalog_view, index, SchemaVersion::new(1).unwrap()).await.unwrap().expect("schema1");
        let sha1 = *SchemaDescriptor::from_schema(&simple_schema()).unwrap().sha();
        assert_eq!(schema1.sha(), &sha1);
        let original_entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("original entry");
        routes(original_entry.metadata(), index);

        let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
        assert!(matches!(coord.tick().await.unwrap(), CoordinatorTick::Acquired { term } if term.get() == 1));
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(coord.configure_node(profile(1, 1, RoleMask::READER, 1, 0, 1)).await.unwrap(), ChangeOutcome::Changed);
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        state_delta(&before, &after, 1, None);
        assert_eq!(coord.manage_index(index, policy_one()).await.unwrap(), ChangeOutcome::Changed);
        let managed = fixture.root().snapshot(b"/quervant/v1/").await;
        state_delta(&after, &managed, 2, Some(managed16(1, 1, &sha1, None)));

        let mut old_node = node_agent(&fixture, 0, RoleMask::READER);
        let old_lease = register(&mut fixture, &mut old_node, 1, 0).await;
        tick_exact(&mut fixture, &mut coord, 3, Some(managed16(1, 1, &sha1, Some((1, 3))))).await;
        let token1 = reader_assignment(&fixture, 0, 1).await;
        assert_eq!((token1.0.get(), token1.1.get()), (3, 1));
        report_pair(&mut fixture, &mut old_node, index, token1, old_lease, 1, (7, [0x71; 32])).await;
        stable(&mut fixture, &mut coord).await;
        let original = fixture.root().snapshot(b"/quervant/v1/").await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        let mut removed = false;
        loop {
            assert!(tokio::time::Instant::now() < deadline, "expiry budget");
            let live = tokio::time::timeout_at(deadline, fixture.root().exact(V)).await.expect("expiry read");
            assert!(tokio::time::Instant::now() < deadline);
            if live.is_none() { break; }
            let tick = tokio::time::timeout_at(deadline, coord.tick()).await.expect("expiry tick").unwrap();
            assert!(tokio::time::Instant::now() < deadline);
            match tick {
                CoordinatorTick::Stable { term } if term.get() == 1 => {}
                CoordinatorTick::Changed { term, state_revision } if term.get() == 1 && state_revision.get() == 4 => { removed = true; break; }
                other => panic!("unexpected expiry tick: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(500).min(deadline.saturating_duration_since(tokio::time::Instant::now()))).await;
        }
        let expiry = fixture.root().snapshot(b"/quervant/v1/").await;
        let mut expired = original.clone();
        assert!(expired.records.remove(V).is_some());
        expired.revision += 1;
        if removed {
            state_delta(&expired, &expiry, 4, Some(managed16(1, 1, &sha1, None)));
        } else {
            assert_eq!(expired, expiry);
            tick_exact(&mut fixture, &mut coord, 4, Some(managed16(1, 1, &sha1, None))).await;
        }
        let no_live = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(no_live.records.get(E), original.records.get(E));
        assert!(!no_live.records.contains_key(V));
        assert_eq!(old_node.tick().await.unwrap_err(), ControlError::LeaseLost);
        assert_eq!(old_node.report(ReportRequest::new(index, 0, token1.0, token1.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::LeaseLost);
        assert_eq!(no_live, fixture.root().snapshot(b"/quervant/v1/").await);

        let mut node = node_agent(&fixture, 0, RoleMask::READER);
        let lease = register(&mut fixture, &mut node, 2, old_lease).await;
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(node.report(ReportRequest::new(index, 0, token1.0, token1.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::StaleAssignment);
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        tick_exact(&mut fixture, &mut coord, 5, Some(managed16(1, 1, &sha1, Some((2, 5))))).await;
        let token2 = reader_assignment(&fixture, 0, 1).await;
        assert_eq!((token2.0.get(), token2.1.get()), (5, 2));
        report_pair(&mut fixture, &mut node, index, token2, lease, 1, (8, [0x72; 32])).await;
        renew(&mut fixture, &mut node).await;
        stable(&mut fixture, &mut coord).await;

        let catalog_view = catalog.view().await.unwrap();
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("entry");
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt2 = catalog.rename(op(2), index, entry.metadata().entry_version(), name("gamma")).await.unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        control_unchanged(&before, &after);
        stable(&mut fixture, &mut coord).await;
        let renamed = view(&fixture, &fixture.pki.observer).await;
        assert!(renamed.managed()[0].catalog_current());
        assert_eq!(reader_assignment(&fixture, 0, 1).await, token2);
        assert_eq!(renamed.managed()[0].shards()[0].readers()[0].observed(),
            ObservedReader::ReportedReady { generation: 8, manifest_digest: [0x72; 32] });
        let catalog_view = catalog.view().await.unwrap();
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("renamed entry");
        assert_eq!(entry.metadata().name(), &name("gamma"));
        routes(entry.metadata(), index);
        renew(&mut fixture, &mut node).await;

        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt3 = catalog.replace_schema(op(3), index, entry.metadata().entry_version(), &schema_b()).await.unwrap();
        control_unchanged(&before, &fixture.root().snapshot(b"/quervant/v1/").await);
        let catalog_view = catalog.view().await.unwrap();
        let schema2 = catalog.get_schema(&catalog_view, index, SchemaVersion::new(2).unwrap()).await.unwrap().expect("schema2");
        let sha2 = *SchemaDescriptor::from_schema(&schema_b()).unwrap().sha();
        assert_eq!(schema2.sha(), &sha2);
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("schema2 entry");
        routes(entry.metadata(), index);
        let invalidated = view(&fixture, &fixture.pki.observer).await;
        assert!(!invalidated.managed()[0].catalog_current());
        assert_eq!(invalidated.managed()[0].shards()[0].readers()[0].observed(), ObservedReader::NotObserved);
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(node.report(ReportRequest::new(index, 0, token2.0, token2.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::StaleAssignment);
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        tick_exact(&mut fixture, &mut coord, 6, Some(managed16(1, 2, &sha2, None))).await;
        let reset = view(&fixture, &fixture.pki.observer).await;
        assert!(reset.managed()[0].catalog_current());
        assert_eq!(reset.managed()[0].schema_version().get(), 2);
        assert!(reset.managed()[0].shards().iter().all(|shard| shard.readers().is_empty()));
        tick_exact(&mut fixture, &mut coord, 7, Some(managed16(1, 2, &sha2, Some((2, 7))))).await;
        let token3 = reader_assignment(&fixture, 0, 1).await;
        assert_eq!((token3.0.get(), token3.1.get()), (7, 2));
        assert_eq!(view(&fixture, &fixture.pki.observer).await.managed()[0].shards()[0].readers()[0].observed(), ObservedReader::NotObserved);
        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(node.report(ReportRequest::new(index, 0, token2.0, token2.1, ReaderReport::Released).unwrap()).await.unwrap_err(), ControlError::StaleAssignment);
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        report_pair(&mut fixture, &mut node, index, token3, lease, 3, (8, [0x72; 32])).await;
        renew(&mut fixture, &mut node).await;
        stable(&mut fixture, &mut coord).await;

        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt4 = catalog.begin_delete_unprovisioned(op(4), index, entry.metadata().entry_version()).await.unwrap();
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        control_unchanged(&before, &after);
        let catalog_view = catalog.view().await.unwrap();
        let entry = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("deleting entry");
        let receipt5 = catalog.finish_delete_unprovisioned(op(5), index, entry.metadata().entry_version()).await.unwrap();
        control_unchanged(&after, &fixture.root().snapshot(b"/quervant/v1/").await);
        assert!(!view(&fixture, &fixture.pki.observer).await.managed()[0].catalog_current());
        tick_exact(&mut fixture, &mut coord, 8, None).await;
        assert!(view(&fixture, &fixture.pki.observer).await.managed().is_empty());
        let catalog_view = catalog.view().await.unwrap();
        let tombstone = catalog.get_by_id(&catalog_view, index).await.unwrap().expect("tombstone");
        assert_eq!(tombstone.metadata().lifecycle(), IndexLifecycle::Deleted);
        assert_eq!(tombstone.metadata().schema_sha(), &sha2);
        routes(tombstone.metadata(), index);

        let before = fixture.root().snapshot(b"/quervant/v1/").await;
        let receipt6 = catalog.create(op(6), name("gamma"), &simple_schema(), 16).await.unwrap();
        let recreated = receipt6.index_id();
        assert_eq!(recreated.get(), 2);
        let after = fixture.root().snapshot(b"/quervant/v1/").await;
        control_unchanged(&before, &after);
        assert!(view(&fixture, &fixture.pki.observer).await.managed().is_empty());
        assert_eq!(coord.manage_index(recreated, policy_one()).await.unwrap(), ChangeOutcome::Changed);
        state_delta(&after, &fixture.root().snapshot(b"/quervant/v1/").await, 9, Some(managed16(2, 1, &sha1, None)));
        let recreated_view = view(&fixture, &fixture.pki.observer).await;
        assert_eq!(recreated_view.managed()[0].index_id(), recreated);
        assert_eq!(recreated_view.managed()[0].shards().len(), 16);
        assert!(recreated_view.managed()[0].shards().iter().all(|shard| shard.readers().is_empty()));
        let final_view = catalog.view().await.unwrap();
        let new_entry = catalog.get_by_id(&final_view, recreated).await.unwrap().expect("new index");
        routes(new_entry.metadata(), recreated);
        let old_entry = catalog.get_by_id(&final_view, index).await.unwrap().expect("old index");
        assert_eq!(old_entry.metadata(), tombstone.metadata());
        for (operation, expected) in [(op(1), &receipt1), (op(2), &receipt2), (op(3), &receipt3), (op(4), &receipt4), (op(5), &receipt5), (op(6), &receipt6)] {
            assert_eq!(catalog.get_receipt(&final_view, operation).await.unwrap().expect("historical receipt"), *expected);
        }
        assert_eq!(catalog.get_schema(&final_view, index, SchemaVersion::new(1).unwrap()).await.unwrap().expect("schema1"), schema1);
        assert_eq!(catalog.get_schema(&final_view, index, SchemaVersion::new(2).unwrap()).await.unwrap().expect("schema2"), schema2);
        fixture.finish().await;
    }).await;
}
