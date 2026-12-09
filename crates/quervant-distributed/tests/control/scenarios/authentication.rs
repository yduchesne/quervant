//! Real authenticated etcd: authentication scenario.

use super::*;

#[tokio::test]
#[ignore = "requires owned three-member etcd v3.6.17; run tests/etcd/run.sh"]
async fn scoped_mtls_rbac_and_wrong_cluster() {
    parent_watchdog("scoped_mtls_rbac_and_wrong_cluster", 180, async move {
        let mut fixture = ClusterFixture::start().await;
        let index = bootstrap_d02(&fixture, 1).await;
        bootstrap_control_or_panic(&fixture).await;

        let mut coord = coordinator(&fixture, &fixture.pki.coord_a, 1);
        assert!(matches!(
            coord.tick().await.unwrap(),
            CoordinatorTick::Acquired { .. }
        ));
        coord
            .configure_node(profile(1, 1, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap();
        coord
            .configure_node(profile(2, 2, RoleMask::READER, 2, 0, 1))
            .await
            .unwrap();
        coord.manage_index(index, policy()).await.unwrap();
        let mut node_a = node_agent(&fixture, 0, RoleMask::READER);
        let mut node_b = node_agent(&fixture, 1, RoleMask::READER);
        for node in [&mut node_a, &mut node_b] {
            assert!(matches!(node.tick().await.unwrap(), NodeTick::Registered { incarnation } if incarnation.get() == 1));
        }
        drive_until_stable(&mut coord, 8).await;
        let (rev_a, inc_a) = reader_assignment(&fixture, 0, 1).await;
        let (rev_b, inc_b) = reader_assignment(&fixture, 0, 2).await;
        assert_eq!((inc_a.get(), inc_b.get()), (1, 1));
        let a_key = b"/quervant/v1/control/nodes/0000000000000001/live".to_vec();
        let b_key = b"/quervant/v1/control/nodes/0000000000000002/live".to_vec();
        let a_lease = fixture.root().exact(&a_key).await.expect("A live").lease;
        let b_lease = fixture.root().exact(&b_key).await.expect("B live").lease;
        assert!(a_lease > 0 && b_lease > 0 && a_lease != b_lease);
        for (seq, phase, generation, digest, report) in [
            (1, 1, 0, [0; 32], ReaderReport::Bootstrapping),
            (2, 2, 7, [0x71; 32], ReaderReport::ReportedReady { generation: 7, manifest_digest: [0x71; 32] }),
        ] {
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(node_a.report(ReportRequest::new(index, 0, rev_a, inc_a, report).unwrap()).await.unwrap(), ChangeOutcome::Changed);
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_raw_delta(&before, &after, &[(a_key.clone(), qctl_record(5, fixture.native(),
                &live_report_body((1, 1, u64::try_from(a_lease).unwrap(), seq, 1),
                    (index.get(), 0, rev_a.get(), phase, generation, digest))), a_lease)], &[]);
        }
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        let before = fixture.root().snapshot(b"/quervant/v1/").await;

        async fn valid_observer_at(fixture: &ClusterFixture) {
            let mut reader = ControlReader::new(fixture.endpoint_for_proxy(&fixture.pki.observer, fixture.client_port_at(0)));
            assert!(reader.view().await.is_ok(), "same-endpoint authenticated observer");
        }

        valid_observer_at(&fixture).await;
        let mut observer_raw = fixture.raw_client(&fixture.pki.observer).await;
        for key in [TERM_KEY, STATE_KEY, LEADER_KEY] {
            assert_eq!(observer_raw.try_put(key, b"x").await, Err(tonic::Code::PermissionDenied));
        }
        let observer_grant = observer_raw.try_grant_empty_lease().await;
        match observer_grant {
            Ok((id, ttl)) => assert!(id > 0 && (15..=30).contains(&ttl)),
            Err(tonic::Code::PermissionDenied) => {}
            other => panic!("unexpected observer grant outcome: {other:?}"),
        }
        valid_observer_at(&fixture).await;
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);

        // Coordinator cannot write a node epoch/live, a catalog name/schema or
        // an unrelated publication key. Its D04-P1 fenced provisioning route
        // (catalog meta/index/ops/provisioning plus the two publication-domain
        // prefixes) is separately proved by the provisioning RBAC case.
        let mut coord_raw = fixture.raw_client(&fixture.pki.coord_a).await;
        assert_eq!(
            coord_raw
                .try_put(b"/quervant/v1/catalog/names/alpha", b"x")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            coord_raw
                .try_put(
                    b"/quervant/v1/catalog/schemas/0000000000000001/0000000000000001",
                    b"x"
                )
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            coord_raw
                .try_put(b"/quervant/v1/publication/other/x", b"x")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            coord_raw
                .try_put(b"/quervant/v1/control/nodes/0000000000000001/epoch", b"x")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            coord_raw
                .try_put(b"/quervant/v1/control/nodes/0000000000000001/live", b"x")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        // Node A cannot write leader/term/state, another node's live/epoch or meta.
        let mut node_raw = fixture.raw_client_at(&fixture.pki.nodes[0], 0).await;
        let b_live = fixture
            .root()
            .exact(b"/quervant/v1/control/nodes/0000000000000002/live")
            .await
            .expect("B live lease");
        for key in [
            b"/quervant/v1/control/term".as_slice(),
            b"/quervant/v1/control/state".as_slice(),
            b"/quervant/v1/control/leader".as_slice(),
            b"/quervant/v1/control/nodes/0000000000000002/epoch".as_slice(),
            b"/quervant/v1/control/nodes/0000000000000002/live".as_slice(),
            META_KEY,
        ] {
            assert_eq!(
                node_raw.try_put(key, b"x").await,
                Err(tonic::Code::PermissionDenied),
                "node A denied {key:?}"
            );
        }
        assert_eq!(
            node_raw
                .try_delete(b"/quervant/v1/control/nodes/0000000000000002/live")
                .await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(
            node_raw
                .try_exact(b"/quervant/v1/control/nodes/0000000000000002/live")
                .await,
            Ok(Some(b_live.clone())),
            "node A reads the exact B live record"
        );
        // Renewing B's attached live lease with node A's identity is denied by
        // actual upstream lease permission checking.
        let ttl = fixture
            .root()
            .lease_time_to_live(b_live.lease)
            .await
            .unwrap();
        assert!(ttl > 0);
        assert_eq!(
            node_raw.try_renew_lease(b_live.lease).await,
            Err(tonic::Code::PermissionDenied)
        );
        assert_eq!(b_live.lease, b_lease);
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
        valid_observer_at(&fixture).await;
        // Outsider authenticates but is denied; wrong native fails closed.
        let mut outsider = ControlReader::new(fixture.endpoints(&fixture.pki.outsider));
        assert_eq!(
            outsider.view().await.unwrap_err(),
            ControlError::PermissionDenied
        );
        let wrong = EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{}", fixture.client_port_at(0)),
            fixture.tls(&fixture.pki.observer),
            quervant_distributed::catalog::ClusterId::from_bytes([0x21; 16]).unwrap(),
            fixture.native() ^ 2,
        )
        .unwrap();
        let mut wrong_reader = ControlReader::new(
            quervant_distributed::control::ControlEndpoints::new(vec![wrong]).unwrap(),
        );
        assert_eq!(
            wrong_reader.view().await.unwrap_err(),
            ControlError::WrongCluster
        );
        let wrong_logical = EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{}", fixture.client_port_at(0)),
            fixture.tls(&fixture.pki.observer),
            quervant_distributed::catalog::ClusterId::from_bytes([0x22; 16]).unwrap(),
            fixture.native(),
        )
        .unwrap();
        let mut wrong_logical_reader = ControlReader::new(
            quervant_distributed::control::ControlEndpoints::new(vec![wrong_logical]).unwrap(),
        );
        assert_eq!(
            wrong_logical_reader.view().await.unwrap_err(),
            ControlError::WrongCluster
        );
        valid_observer_at(&fixture).await;
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);

        // Product-level TLS negatives use the same structurally valid PEMs.
        fn material(
            cert: &std::path::Path,
            key: &std::path::Path,
            ca: &std::path::Path,
            dns: &str,
        ) -> ClientTlsMaterial {
            ClientTlsMaterial::new(
                std::fs::read(cert).unwrap(),
                std::fs::read(key).unwrap(),
                std::fs::read(ca).unwrap(),
                dns,
            )
            .unwrap()
        }
        let port = fixture.client_port_at(0);
        let native = fixture.native();
        let product_negative = |mat: ClientTlsMaterial| {
            let config = EtcdCatalogConfig::new(
                format!("https://127.0.0.1:{port}"), mat,
                ClusterId::from_bytes([0x21; 16]).unwrap(), native,
            ).unwrap();
            let mut reader = ControlReader::new(ControlEndpoints::new(vec![config]).unwrap());
            async move { reader.view().await }
        };

        type TlsProbe<'a> = (
            &'a std::path::Path,
            Option<(&'a std::path::Path, &'a std::path::Path)>,
            &'a str,
        );
        async fn tls_differential(
            fixture: &mut ClusterFixture,
            case: &str,
            neg: TlsProbe<'_>,
            pos: TlsProbe<'_>,
            expected_meta: control::fixture::RawRecord,
            native: u64,
            member: u64,
        ) {
            let port = fixture.client_port_at(0);
            let before = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(before.native_id, native, "{case}: native");
            assert!(before.revision > 0, "{case}: revision");
            assert_eq!(
                before.records.get(META_KEY),
                Some(&expected_meta),
                "{case}: admitted metadata"
            );
            assert_eq!(expected_meta.lease, 0, "{case}: metadata is durable");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            // Cursor the live member 0 log immediately before the raw probe.
            // Only complete lines appended after it may corroborate rejection.
            let cursor = fixture.member_log_cursor(0);
            let negative = control::fixture::RawClient::tls_first_read(
                neg.0, neg.1, neg.2, port, deadline, native, member,
            )
            .await;
            let _label = match &negative {
                Ok(_) => panic!("{case}: negative TLS read unexpectedly succeeded"),
                Err(error) => {
                    control::fixture::tls_diag(case, "negative", error);
                    // Every accepted no-client negative, including transport
                    // representations, requires independently observed
                    // server-side certificate rejection.
                    let observed = if case == "R06-tls-no-client" {
                        let evidence = fixture
                            .await_client_certificate_rejection(cursor, deadline)
                            .await
                            .unwrap_or_else(|reason| {
                                panic!(
                                    "{case}: missing correlated certificate rejection: {reason}"
                                )
                            });
                        println!(
                            "TLS probe {case} server-evidence remote={} msg={:?}",
                            evidence.remote_addr, evidence.message
                        );
                        true
                    } else {
                        false
                    };
                    control::fixture::tls_admitted_label(case, error, observed)
                        .unwrap_or_else(|| panic!("{case}: non-admissible TLS rejection"))
                }
            };
            let positive = control::fixture::RawClient::tls_first_read(
                pos.0, pos.1, pos.2, port, deadline, native, member,
            )
            .await;
            let (pos_native, pos_member, pos_revision, pos_record) = match positive {
                Ok(value) => value,
                Err(error) => {
                    control::fixture::tls_diag(case, "positive", &error);
                    panic!("{case}: positive TLS counterpart failed");
                }
            };
            assert_eq!((pos_native, pos_member), (native, member), "{case}: positive identity");
            assert_eq!(pos_revision, before.revision, "{case}: positive revision");
            assert_eq!(pos_record.as_ref(), Some(&expected_meta), "{case}: positive META");
            assert!(
                tokio::time::Instant::now() < deadline,
                "{case}: positive crossed deadline"
            );
            let after = fixture.root().snapshot(b"/quervant/v1/").await;
            assert_eq!(before, after, "{case}: persisted state changed");

        }

        let expected_meta = before
            .records
            .get(META_KEY)
            .expect("admitted metadata")
            .clone();
        let member = fixture.member_id(0).expect("ready member");
        let native = fixture.native();
        let ca = fixture.pki.ca.clone();
        let untrusted_ca = fixture.pki.untrusted_ca.clone();
        let obs_cert = fixture.pki.observer.cert.clone();
        let obs_key = fixture.pki.observer.key.clone();
        let coord_cert = fixture.pki.coord_a.cert.clone();
        let coord_key = fixture.pki.coord_a.key.clone();
        let dup_cert = fixture.pki.untrusted_dup.cert.clone();
        let dup_key = fixture.pki.untrusted_dup.key.clone();

        // Fixed order and exact single-dimension differential tuples.
        let cases: Vec<(&str, TlsProbe<'_>, TlsProbe<'_>, Option<ClientTlsMaterial>)> = vec![
            (
                "R06-tls-no-client",
                (&ca, None, "localhost"),
                (&ca, Some((&obs_cert, &obs_key)), "localhost"),
                None,
            ),
            (
                "R06-tls-ca",
                (&untrusted_ca, Some((&obs_cert, &obs_key)), "localhost"),
                (&ca, Some((&obs_cert, &obs_key)), "localhost"),
                Some(material(&obs_cert, &obs_key, &untrusted_ca, "localhost")),
            ),
            (
                "R06-tls-dns",
                (&ca, Some((&obs_cert, &obs_key)), "wrong.example"),
                (&ca, Some((&obs_cert, &obs_key)), "localhost"),
                Some(material(&obs_cert, &obs_key, &ca, "wrong.example")),
            ),
            (
                "R06-tls-untrusted",
                (&ca, Some((&dup_cert, &dup_key)), "localhost"),
                (&ca, Some((&coord_cert, &coord_key)), "localhost"),
                Some(material(&dup_cert, &dup_key, &ca, "localhost")),
            ),
        ];
        for (case, neg, pos, product) in cases {
            valid_observer_at(&fixture).await;
            tls_differential(
                &mut fixture,
                case,
                neg,
                pos,
                expected_meta.clone(),
                native,
                member,
            )
            .await;
            valid_observer_at(&fixture).await;
            renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
            assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            if let Some(mat) = product {
                valid_observer_at(&fixture).await;
                match product_negative(mat).await {
                    Err(error @ (ControlError::Unavailable | ControlError::Deadline)) => {
                        println!("TLS product error {case} {error:?}");
                    }
                    other => panic!("{case}: unexpected product TLS result: {other:?}"),
                }
                valid_observer_at(&fixture).await;
                renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
                assert_eq!(before, fixture.root().snapshot(b"/quervant/v1/").await);
            }
        }
        // Mismatched cert/key is a local TLS-configuration negative: the raw
        // constructor fails exactly at tls config, and the product maps that
        // accepted CatalogError::InvalidInput to ControlError::CorruptMetadata.
        valid_observer_at(&fixture).await;
        let before_mismatch = fixture.root().snapshot(b"/quervant/v1/").await;
        match control::fixture::RawClient::connect(
            &fixture.pki.ca,
            Some((&fixture.pki.coord_a.cert, &fixture.pki.coord_b.key)),
            "localhost",
            fixture.client_port_at(0),
        )
        .await
        {
            Err(label) if label == "tls config" => {}
            Err(label) => panic!("mismatch raw stage wrong: {label}"),
            Ok(_) => panic!("mismatch raw connect unexpectedly succeeded"),
        }
        valid_observer_at(&fixture).await;
        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        assert_eq!(before_mismatch, fixture.root().snapshot(b"/quervant/v1/").await);
        valid_observer_at(&fixture).await;
        let mismatch_config = EtcdCatalogConfig::new(
            format!("https://127.0.0.1:{}", fixture.client_port_at(0)),
            material(
                &fixture.pki.coord_a.cert,
                &fixture.pki.coord_b.key,
                &fixture.pki.ca,
                "localhost",
            ),
            ClusterId::from_bytes([0x21; 16]).unwrap(),
            fixture.native(),
        )
        .unwrap();
        let mut mismatch_reader =
            ControlReader::new(ControlEndpoints::new(vec![mismatch_config]).unwrap());
        match mismatch_reader.view().await {
            Err(ControlError::CorruptMetadata) => {}
            other => panic!("mismatch product stage wrong: {other:?}"),
        }
        let mut valid_observer = ControlReader::new(
            fixture.endpoint_for_proxy(&fixture.pki.observer, fixture.client_port_at(0)),
        );
        assert!(valid_observer.view().await.is_ok());
        let after_mismatch = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(before_mismatch, after_mismatch, "mismatch wrote nothing");

        renew_r06(&mut fixture, &mut coord, &mut node_a, &mut node_b, 1).await;
        let after_denials = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_scope(&before, &after_denials, &[], &[]);

        assert_eq!(before, after_denials, "denied attempts changed nothing");

        // Observer cannot acquire after an explicit resign.
        let before_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(coord.resign().await.unwrap(), ChangeOutcome::Changed);
        let after_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_resign,
            &after_resign,
            &[],
            &[b"/quervant/v1/control/leader".to_vec()],
        );
        let old_leader_lease = before_resign.records.get(LEADER_KEY).expect("old leader").lease;
        let before_resign = after_resign;
        let mut observer = Coordinator::new(
            fixture.endpoints(&fixture.pki.observer),
            CoordinatorId::new(9).unwrap(),
        );
        let observer_election = observer.tick().await.unwrap_err();
        if observer_grant.is_ok() {
            assert_eq!(observer_election, ControlError::AmbiguousWrite);
        } else {
            assert_eq!(observer_election, ControlError::PermissionDenied);
        }
        let after_resign = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_eq!(before_resign, after_resign, "denied election wrote nothing");
        assert!(!after_resign.records.contains_key(LEADER_KEY));

        // A valid coordinator reacquires and normal node reporting continues.
        let mut winner = coordinator(&fixture, &fixture.pki.coord_b, 2);
        let acquired = winner.tick().await.unwrap();
        assert!(matches!(acquired, CoordinatorTick::Acquired { term } if term.get() == 2));
        let successor = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_election_delta(&after_resign, &successor, 2, 2, old_leader_lease);
        renew_r06(&mut fixture, &mut winner, &mut node_a, &mut node_b, 2).await;
        assert_eq!((rev_a, inc_a), reader_assignment(&fixture, 0, 1).await);
        assert_eq!((rev_b, inc_b), reader_assignment(&fixture, 0, 2).await);
        assert_eq!(successor, fixture.root().snapshot(b"/quervant/v1/").await);
        let before_report = fixture.root().snapshot(b"/quervant/v1/").await;
        let outcome = node_a
            .report(
                ReportRequest::new(
                    index,
                    0,
                    rev_a,
                    inc_a,
                    ReaderReport::ReportedReady {
                        generation: 8,
                        manifest_digest: [0x72; 32],
                    },
                )
                .unwrap(),
            )
            .await
            .expect("original token report");
        assert_eq!(outcome, ChangeOutcome::Changed);
        let after_report = fixture.root().snapshot(b"/quervant/v1/").await;
        assert_raw_delta(
            &before_report,
            &after_report,
            &[(
                b"/quervant/v1/control/nodes/0000000000000001/live".to_vec(),
                qctl_record(
                    5,
                    fixture.native(),
                    &live_report_body(
                        (1, 1, u64::try_from(a_lease).unwrap(), 3, 1),
                        (index.get(), 0, rev_a.get(), 2, 8, [0x72; 32]),
                    ),
                ),
                a_lease,
            )],
            &[],
        );
        renew_r06(&mut fixture, &mut winner, &mut node_a, &mut node_b, 2).await;
        assert_eq!(after_report, fixture.root().snapshot(b"/quervant/v1/").await);

        fixture.finish().await;
    })
    .await;
}
