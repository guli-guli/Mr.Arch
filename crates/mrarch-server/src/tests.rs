//! Live in-process integration & unit tests for `mrarch-server` (`TeamworkServer` on
//! `127.0.0.1:0` tested end-to-end via `TeamworkClient`).

use crate::{SendRequest, TeamworkClient, TeamworkError, TeamworkServer};
use mrarch_core::{BimElement, Document, Op, OpeningKind, Vec2d, WallJustification};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempTeamworkDir {
    path: PathBuf,
}

impl TempTeamworkDir {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "mrarch-server-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempTeamworkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn build_teamwork_fixture_doc() -> Document {
    let mut doc = Document::new("岚·建筑设计 Teamwork Pavilion");
    // Wall #1 + Window #2 + Door #3 (indivisible wall-opening group)
    doc.apply_op(Op::AddElement {
        element: BimElement::Wall {
            id: 1,
            name: "South Wall".into(),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::new(0.0, 0.0),
            end: Vec2d::new(10_000.0, 0.0),
            thickness_mm: 240.0,
            height_mm: 3_300.0,
            base_offset_mm: 0.0,
            justification: WallJustification::Center,
            exterior_side_left: false,
            material: "Concrete".into(),
        },
    })
    .unwrap();
    doc.apply_op(Op::Batch {
        ops: vec![
            Op::AddElement {
                element: BimElement::Opening {
                    id: 2,
                    name: "South Window".into(),
                    host_wall_id: 1,
                    opening_kind: OpeningKind::Window,
                    offset_along_mm: 5_000.0,
                    width_mm: 2_000.0,
                    height_mm: 1_500.0,
                    sill_height_mm: 900.0,
                    swing_positive: true,
                },
            },
            Op::AddElement {
                element: BimElement::Opening {
                    id: 3,
                    name: "South Door".into(),
                    host_wall_id: 1,
                    opening_kind: OpeningKind::Door,
                    offset_along_mm: 1_500.0,
                    width_mm: 1_000.0,
                    height_mm: 2_200.0,
                    sill_height_mm: 0.0,
                    swing_positive: true,
                },
            },
            Op::AddElement {
                element: BimElement::Column {
                    id: 4,
                    name: "North Timber Column".into(),
                    story_id: 1,
                    layer: "Columns".into(),
                    center: Vec2d::new(5_000.0, 6_000.0),
                    width_mm: 350.0,
                    depth_mm: 350.0,
                    height_mm: 3_300.0,
                    circular: true,
                    material: "Timber".into(),
                },
            },
            Op::AddElement {
                element: BimElement::Slab {
                    id: 5,
                    name: "Ground Slab".into(),
                    story_id: 1,
                    layer: "Slabs".into(),
                    outer_loop: Document::rect_loop(0.0, 0.0, 10_000.0, 8_000.0),
                    holes: Vec::new(),
                    thickness_mm: 200.0,
                    offset_mm: 0.0,
                    material: "Concrete".into(),
                },
            },
        ],
    })
    .unwrap();
    doc
}

#[test]
fn health_publish_list_and_multi_user_join_over_live_tcp() {
    let dir = TempTeamworkDir::new("publish-join");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::new(server.base_url())
        .unwrap()
        .with_timeout(Duration::from_secs(5));

    let health = client.health().unwrap();
    assert_eq!(health.status, "ok");
    assert_eq!(health.project_count, 0);

    let doc = build_teamwork_fixture_doc();
    let pub_resp = client
        .publish_project_with_id(Some("pavilion-alpha"), &doc)
        .unwrap();
    assert_eq!(pub_resp.project_id, "pavilion-alpha");
    assert_eq!(pub_resp.revision, doc.revision);

    let projects = client.list_projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].element_count, 5);

    let alice_join = client.join("pavilion-alpha", "alice").unwrap();
    let bob_join = client.join("pavilion-alpha", "bob").unwrap();
    assert_eq!(alice_join.document.elements.len(), 5);
    assert_eq!(
        bob_join.document.teamwork_project_id.as_deref(),
        Some("pavilion-alpha")
    );
    assert_eq!(bob_join.active_users, vec!["alice", "bob"]);

    server.shutdown();
}

#[test]
fn exclusive_reservation_auto_groups_wall_and_hosted_openings_and_reports_conflict_owners() {
    let dir = TempTeamworkDir::new("wall-group-lock");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());

    let pub_resp = client
        .publish_project(&build_teamwork_fixture_doc())
        .unwrap();
    let pid = &pub_resp.project_id;

    // Alice reserves ONLY Wall #1 -> server auto-groups hosted Window #2 and Door #3!
    let res = client.reserve(pid, "alice", &[1]).unwrap();
    assert_eq!(res.reserved_ids, vec![1, 2, 3]);
    assert_eq!(res.reservations.get(&2).map(String::as_str), Some("alice"));
    assert_eq!(res.reservations.get(&3).map(String::as_str), Some("alice"));

    // Bob tries to reserve Window #2 (or batch [2, 4]) -> atomic rejection with conflict owners!
    let err = client.reserve(pid, "bob", &[2, 4]).unwrap_err();
    match err {
        TeamworkError::ReservationConflict { conflicts, .. } => {
            assert_eq!(conflicts.get(&1).map(String::as_str), Some("alice"));
            assert_eq!(conflicts.get(&2).map(String::as_str), Some("alice"));
            assert_eq!(conflicts.get(&3).map(String::as_str), Some("alice"));
        }
        other => panic!("expected ReservationConflict, got {other:?}"),
    }
    // Verify atomic rollback: Column #4 was NOT partially locked by Bob's failed batch request!
    let snap = client.fetch_snapshot(pid).unwrap();
    assert!(!snap.reservations.contains_key(&4));

    // Bob reserves Column #4 cleanly; releasing empty list releases all locks held by Alice
    let bob_res = client.reserve(pid, "bob", &[4]).unwrap();
    assert_eq!(bob_res.reserved_ids, vec![4]);

    let rel_alice = client.release(pid, "alice", &[]).unwrap();
    assert_eq!(rel_alice.released_ids, vec![1, 2, 3]);
    assert_eq!(rel_alice.reservations.len(), 1);
    assert_eq!(
        rel_alice.reservations.get(&4).map(String::as_str),
        Some("bob")
    );

    // Now Bob can reserve Door #3, which auto-groups [1, 2, 3]!
    let bob_wall_group = client.reserve(pid, "bob", &[3]).unwrap();
    assert_eq!(bob_wall_group.reserved_ids, vec![1, 2, 3]);

    server.shutdown();
}

#[test]
fn unauthorized_send_without_reservation_is_rejected_without_mutating_project() {
    let dir = TempTeamworkDir::new("unauth-send");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());

    let doc = build_teamwork_fixture_doc();
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    // 1. Mallory tries to delete unreserved Slab #5 without reserving it first
    let err1 = client
        .send(
            &pid,
            &SendRequest::new(
                "mallory",
                base_rev,
                vec![Op::RemoveElement { id: 5 }],
                false,
            ),
        )
        .unwrap_err();
    match err1 {
        TeamworkError::UnauthorizedReservation { unreserved_ids, .. } => {
            assert_eq!(unreserved_ids, vec![5]);
        }
        other => panic!("expected UnauthorizedReservation, got {other:?}"),
    }

    // 2. Alice reserves Wall #1; Mallory tries to modify Wall #1 (or add a window onto Alice's locked Wall #1)
    client.reserve(&pid, "alice", &[1]).unwrap();
    let err2 = client
        .send(
            &pid,
            &SendRequest::new(
                "mallory",
                base_rev,
                vec![Op::RemoveElement { id: 1 }],
                false,
            ),
        )
        .unwrap_err();
    match err2 {
        TeamworkError::UnauthorizedReservation { conflicts, .. } => {
            assert_eq!(conflicts.get(&1).map(String::as_str), Some("alice"));
        }
        other => panic!("expected UnauthorizedReservation with Alice conflict, got {other:?}"),
    }

    let snap = client.fetch_snapshot(&pid).unwrap();
    assert_eq!(snap.revision, base_rev);
    assert_eq!(snap.elements.len(), 5);

    server.shutdown();
}

#[test]
fn disjoint_concurrent_sends_rebase_cleanly_and_release_after_send_works() {
    let dir = TempTeamworkDir::new("disjoint-rebase");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());

    let doc = build_teamwork_fixture_doc();
    let pid = client.publish_project(&doc).unwrap().project_id;

    // Both Alice and Bob join at base_rev (revision == 2, next_element_id == 6)
    let mut alice_doc = client.join(&pid, "alice").unwrap().document;
    let mut bob_doc = client.join(&pid, "bob").unwrap().document;
    let base_rev = alice_doc.revision;
    assert_eq!(base_rev, bob_doc.revision);

    // Alice locks Wall #1 (+ openings #2, #3); Bob locks Column #4
    client.reserve(&pid, "alice", &[1]).unwrap();
    client.reserve(&pid, "bob", &[4]).unwrap();

    // Alice modifies Wall #1 height to 3900mm AND locally adds a new element (allocates ID #6)
    let mut updated_wall = alice_doc.elements.get(&1).unwrap().clone();
    if let BimElement::Wall { height_mm, .. } = &mut updated_wall {
        *height_mm = 3_900.0;
    }
    let alice_new_id = alice_doc.alloc_element_id();
    assert_eq!(alice_new_id, 6);
    let alice_new_col = BimElement::Column {
        id: alice_new_id,
        name: "Alice Courtyard Post".into(),
        story_id: 1,
        layer: "Columns".into(),
        center: Vec2d::new(2_000.0, 4_000.0),
        width_mm: 300.0,
        depth_mm: 300.0,
        height_mm: 3_300.0,
        circular: true,
        material: "Timber".into(),
    };

    // Alice sends first with `release_after_send = true`
    let alice_send = client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![
                    Op::UpdateElement {
                        element: updated_wall,
                    },
                    Op::AddElement {
                        element: alice_new_col,
                    },
                ],
                true,
            ),
        )
        .unwrap();
    assert_eq!(alice_send.revision, base_rev + 1);
    assert!(!alice_send.rebased);
    // Alice's locks [1, 2, 3] were released, while Bob's lock [4] remains intact!
    assert!(!alice_send.reservations.contains_key(&1));
    assert_eq!(
        alice_send.reservations.get(&4).map(String::as_str),
        Some("bob")
    );

    // Concurrently, Bob (STILL at stale `base_rev`!) updates Column #4 AND adds a new Room
    // whose local `alloc_element_id()` ALSO produced colliding ID #6!
    let mut updated_col = bob_doc.elements.get(&4).unwrap().clone();
    if let BimElement::Column { height_mm, .. } = &mut updated_col {
        *height_mm = 4_200.0;
    }
    let bob_local_id = bob_doc.alloc_element_id();
    assert_eq!(bob_local_id, 6);
    let bob_new_room = BimElement::Room {
        id: bob_local_id,
        name: "茶室".into(),
        story_id: 1,
        category: "Hospitality".into(),
        boundary: Document::rect_loop(0.0, 0.0, 4_000.0, 4_000.0),
    };

    let bob_send = client
        .send(
            &pid,
            &SendRequest::new(
                "bob",
                base_rev,
                vec![
                    Op::UpdateElement {
                        element: updated_col,
                    },
                    Op::AddElement {
                        element: bob_new_room,
                    },
                ],
                true,
            ),
        )
        .unwrap();
    assert_eq!(bob_send.revision, base_rev + 2);
    assert!(bob_send.rebased);
    assert!(bob_send.reservations.is_empty());
    // Bob's colliding ID #6 was cleanly rebased to #7 without clobbering Alice's #6!
    assert_eq!(bob_send.delta_report.added_ids, vec![7]);
    assert_eq!(bob_send.delta_report.modified_ids, vec![4]);

    // Verify incremental `receive?since={base_rev}` returns both changelog entries in order
    let rx = client.receive(&pid, base_rev).unwrap();
    assert_eq!(rx.revision, base_rev + 2);
    assert_eq!(rx.changes.len(), 2);
    assert_eq!(rx.changes[0].user, "alice");
    assert_eq!(rx.changes[1].user, "bob");
    assert!(rx.changes[1].rebased);

    let rx_latest = client.receive(&pid, base_rev + 1).unwrap();
    assert_eq!(rx_latest.changes.len(), 1);
    assert_eq!(rx_latest.changes[0].user, "bob");

    // Verify final authoritative snapshot has all 7 elements intact
    let final_snap = client.fetch_snapshot(&pid).unwrap();
    assert_eq!(final_snap.elements.len(), 7);
    assert_eq!(
        final_snap.elements.get(&6).unwrap().name(),
        "Alice Courtyard Post"
    );
    assert_eq!(final_snap.elements.get(&7).unwrap().name(), "茶室");

    server.shutdown();
}

#[test]
fn overlapping_stale_base_revision_edit_is_rejected_with_rebase_conflict() {
    let dir = TempTeamworkDir::new("rebase-conflict");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());

    let doc = build_teamwork_fixture_doc();
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    // Alice reserves Column #4, edits it, and releases lock (`rev = base_rev + 1`)
    client.reserve(&pid, "alice", &[4]).unwrap();
    let mut col_a = doc.elements.get(&4).unwrap().clone();
    if let BimElement::Column { height_mm, .. } = &mut col_a {
        *height_mm = 3_800.0;
    }
    client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![Op::UpdateElement { element: col_a }],
                true,
            ),
        )
        .unwrap();

    // Bob now reserves Column #4, but tries to send an edit computed against stale `base_rev`!
    client.reserve(&pid, "bob", &[4]).unwrap();
    let mut col_b = doc.elements.get(&4).unwrap().clone();
    if let BimElement::Column { height_mm, .. } = &mut col_b {
        *height_mm = 3_100.0;
    }
    let err = client
        .send(
            &pid,
            &SendRequest::new(
                "bob",
                base_rev,
                vec![Op::UpdateElement { element: col_b }],
                true,
            ),
        )
        .unwrap_err();
    assert!(
        matches!(err, TeamworkError::RebaseConflict(_)),
        "expected RebaseConflict on stale overlapping edit, got {err:?}"
    );

    server.shutdown();
}

#[test]
fn atomic_disk_persistence_reloads_snapshot_changelog_and_reservations_after_restart() {
    let dir = TempTeamworkDir::new("disk-reload");
    let pid = {
        let server1 = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
        let client1 = TeamworkClient::from_addr(server1.addr());
        let doc = build_teamwork_fixture_doc();
        let base_rev = doc.revision;
        let pid = client1
            .publish_project_with_id(Some("teahouse-persist"), &doc)
            .unwrap()
            .project_id;

        client1.reserve(&pid, "alice", &[4]).unwrap();
        let mut col = doc.elements.get(&4).unwrap().clone();
        if let BimElement::Column {
            width_mm, depth_mm, ..
        } = &mut col
        {
            *width_mm = 420.0;
            *depth_mm = 420.0;
        }
        // Keep reservation after send (`release_after_send = false`)
        client1
            .send(
                &pid,
                &SendRequest::new(
                    "alice",
                    base_rev,
                    vec![Op::UpdateElement { element: col }],
                    false,
                ),
            )
            .unwrap();

        // Verify exact disk artifacts exist
        let pdir = dir.path.join(&pid);
        assert!(pdir.join("snapshot.mrarch.json").is_file());
        assert!(pdir.join("changelog.jsonl").is_file());
        assert!(pdir.join("reservations.json").is_file());

        server1.shutdown();
        pid
    };

    // Start a brand-new server instance pointing at the same `data_dir`
    let server2 = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client2 = TeamworkClient::from_addr(server2.addr());

    let listed = client2.list_projects().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].project_id, pid);
    assert_eq!(listed[0].active_reservations, 1);

    let snap = client2.fetch_snapshot(&pid).unwrap();
    assert_eq!(snap.reservations.get(&4).map(String::as_str), Some("alice"));
    if let BimElement::Column { width_mm, .. } = snap.elements.get(&4).unwrap() {
        assert!((width_mm - 420.0).abs() < 1e-6);
    } else {
        panic!("expected Column #4");
    }

    let rx = client2.receive(&pid, 0).unwrap();
    assert_eq!(rx.changes.len(), 1);
    assert_eq!(rx.changes[0].user, "alice");

    server2.shutdown();
}

#[test]
fn teamwork_client_decodes_chunked_transfer_encoding_and_server_handles_chunked_post() {
    // 1. Verify TeamworkClient decodes a genuine HTTP/1.1 `Transfer-Encoding: chunked` response
    let mock_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_thread = thread::spawn(move || {
        let (mut stream, _) = mock_listener.accept().unwrap();
        let mut req_buf = [0u8; 512];
        let _ = stream.read(&mut req_buf);
        let body_part1 = br#"{"status":"ok","service":"mrarch-"#;
        let body_part2 = br#"server","version":"0.2.0","project_count":3}"#;
        let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
        stream.write_all(header.as_bytes()).unwrap();
        write!(stream, "{:X}\r\n", body_part1.len()).unwrap();
        stream.write_all(body_part1).unwrap();
        stream.write_all(b"\r\n").unwrap();
        write!(stream, "{:X}\r\n", body_part2.len()).unwrap();
        stream.write_all(body_part2).unwrap();
        stream.write_all(b"\r\n0\r\n\r\n").unwrap();
        stream.flush().unwrap();
    });

    let mock_client = TeamworkClient::from_addr(mock_addr);
    let h = mock_client.health().unwrap();
    assert_eq!(h.status, "ok");
    assert_eq!(h.project_count, 3);
    mock_thread.join().unwrap();

    // 2. Verify TeamworkServer accepts a chunked HTTP/1.1 POST request
    let dir = TempTeamworkDir::new("chunked-req");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());
    let pid = client
        .publish_project(&build_teamwork_fixture_doc())
        .unwrap()
        .project_id;

    let mut raw_stream = TcpStream::connect(server.addr()).unwrap();
    let chunk = br#"{"user":"chunked-architect"}"#;
    let raw_req = format!(
        "POST /api/v1/projects/{pid}/join HTTP/1.1\r\n\
         Host: {}\r\n\
         Transfer-Encoding: chunked\r\n\
         Connection: close\r\n\r\n\
         {:X}\r\n{}\r\n0\r\n\r\n",
        server.addr(),
        chunk.len(),
        std::str::from_utf8(chunk).unwrap()
    );
    raw_stream.write_all(raw_req.as_bytes()).unwrap();
    let mut raw_resp = String::new();
    raw_stream.read_to_string(&mut raw_resp).unwrap();
    assert!(raw_resp.starts_with("HTTP/1.1 200 OK"), "got {raw_resp}");
    assert!(raw_resp.contains("chunked-architect"));

    server.shutdown();
}

#[test]
fn multithreaded_parallel_teammates_stress_and_fast_graceful_shutdown() {
    let dir = TempTeamworkDir::new("parallel-stress");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let addr = server.addr();
    let client = TeamworkClient::from_addr(addr);

    let mut doc = Document::new("Parallel Stress");
    for i in 1..=8u64 {
        doc.apply_op(Op::AddElement {
            element: BimElement::Column {
                id: i,
                name: format!("Col {i}"),
                story_id: 1,
                layer: "Columns".into(),
                center: Vec2d::new(i as f64 * 2_000.0, 0.0),
                width_mm: 300.0,
                depth_mm: 300.0,
                height_mm: 3_300.0,
                circular: true,
                material: "Concrete".into(),
            },
        })
        .unwrap();
    }
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    // 8 threads concurrently join, reserve their disjoint column, mutate it, and send & release
    let mut handles = Vec::new();
    for i in 1..=8u64 {
        let pid_clone = pid.clone();
        handles.push(thread::spawn(move || {
            let c = TeamworkClient::from_addr(addr);
            let user = format!("arch-{i}");
            let joined = c.join(&pid_clone, &user).unwrap();
            c.reserve(&pid_clone, &user, &[i]).unwrap();
            let mut col = joined.document.elements.get(&i).unwrap().clone();
            if let BimElement::Column { height_mm, .. } = &mut col {
                *height_mm = 3_300.0 + i as f64 * 100.0;
            }
            c.send(
                &pid_clone,
                &SendRequest::new(
                    &user,
                    base_rev,
                    vec![Op::UpdateElement { element: col }],
                    true,
                ),
            )
            .unwrap();
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let final_snap = client.fetch_snapshot(&pid).unwrap();
    assert_eq!(final_snap.revision, base_rev + 8);
    assert!(final_snap.reservations.is_empty());
    for i in 1..=8u64 {
        if let BimElement::Column { height_mm, .. } = final_snap.elements.get(&i).unwrap() {
            assert!((*height_mm - (3_300.0 + i as f64 * 100.0)).abs() < 1e-6);
        }
    }

    let t0 = std::time::Instant::now();
    server.shutdown();
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "graceful shutdown should be near-instant"
    );
}

#[test]
fn invalid_project_slugs_missing_projects_and_cross_user_release_are_rejected() {
    let dir = TempTeamworkDir::new("slug-and-release-guards");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());
    let doc = build_teamwork_fixture_doc();

    // Path traversal slugs must be rejected with BadRequest
    for bad_slug in ["../escape", ".hidden", "a/b", ""] {
        if !bad_slug.is_empty() {
            assert!(matches!(
                client.publish_project_with_id(Some(bad_slug), &doc),
                Err(TeamworkError::BadRequest(_))
            ));
        }
    }

    let pid = client
        .publish_project_with_id(Some("valid-slug_01"), &doc)
        .unwrap()
        .project_id;
    // Duplicate slug rejected
    assert!(matches!(
        client.publish_project_with_id(Some("valid-slug_01"), &doc),
        Err(TeamworkError::BadRequest(_))
    ));

    // Missing project returns ProjectNotFound (404)
    assert!(matches!(
        client.join("non-existent-project", "alice"),
        Err(TeamworkError::ProjectNotFound(_))
    ));

    // Cross-user release attempt is rejected with 403 UnauthorizedReservation
    client.reserve(&pid, "alice", &[4]).unwrap();
    assert!(matches!(
        client.release(&pid, "bob", &[4]),
        Err(TeamworkError::UnauthorizedReservation { .. })
    ));

    server.shutdown();
}

#[test]
fn deleting_reserved_wall_cascades_openings_and_cleans_group_locks() {
    let dir = TempTeamworkDir::new("cascade-wall-delete");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());
    let doc = build_teamwork_fixture_doc();
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    // Alice reserves Wall #1 (auto-grouping #1, #2, #3) and deletes Wall #1 without release_after_send
    let r = client.reserve(&pid, "alice", &[1]).unwrap();
    assert_eq!(r.reserved_ids, vec![1, 2, 3]);

    let send_res = client
        .send(
            &pid,
            &SendRequest::new("alice", base_rev, vec![Op::RemoveElement { id: 1 }], false),
        )
        .unwrap();
    assert_eq!(send_res.delta_report.removed_ids, vec![1, 2, 3]);
    // Reservations on deleted wall and its cascaded openings are automatically pruned
    assert!(send_res.reservations.is_empty());

    server.shutdown();
}

#[test]
fn adding_new_opening_to_reserved_wall_extends_lock_group_automatically() {
    let dir = TempTeamworkDir::new("extend-wall-group");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());
    let mut doc = build_teamwork_fixture_doc();
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    client.reserve(&pid, "alice", &[1]).unwrap();
    let new_win_id = doc.alloc_element_id();
    let send_res = client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![Op::AddElement {
                    element: BimElement::Opening {
                        id: new_win_id,
                        name: "Clerestory Window".into(),
                        host_wall_id: 1,
                        opening_kind: OpeningKind::Window,
                        offset_along_mm: 8_000.0,
                        width_mm: 1_200.0,
                        height_mm: 900.0,
                        sill_height_mm: 2_100.0,
                        swing_positive: true,
                    },
                }],
                false,
            ),
        )
        .unwrap();

    // Newly added opening on Alice's reserved Wall #1 is auto-locked for Alice!
    assert_eq!(
        send_res.reservations.get(&new_win_id).map(String::as_str),
        Some("alice")
    );

    server.shutdown();
}

#[test]
fn c01_nested_concurrent_wall_and_opening_creation_avoids_self_hosting_and_exposes_id_remap() {
    let dir = TempTeamworkDir::new("c01-nested-rebase");
    let base_doc = build_teamwork_fixture_doc();
    let base_rev = base_doc.revision;

    let pid = {
        let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
        let client = TeamworkClient::from_addr(server.addr());
        let pid = client.publish_project(&base_doc).unwrap().project_id;

        // Alice creates Column #6 from base_rev
        let alice_col = BimElement::Column {
            id: 6,
            name: "Alice Column 6".into(),
            story_id: 1,
            layer: "Columns".into(),
            center: Vec2d::new(3_000.0, 3_000.0),
            width_mm: 300.0,
            depth_mm: 300.0,
            height_mm: 3_300.0,
            circular: true,
            material: "Timber".into(),
        };
        let alice_res = client
            .send(
                &pid,
                &SendRequest::new(
                    "alice",
                    base_rev,
                    vec![Op::AddElement { element: alice_col }],
                    true,
                ),
            )
            .unwrap();
        assert!(alice_res.id_remap.is_empty());

        // From the SAME stale base_rev, Bob sends a nested batch creating Wall #6 and Opening #7 hosted on #6,
        // plus selecting [6, 7]. Wall #6 must remap outside {1..=6} U {6, 7} -> #8, keeping Opening #7 hosted on #8!
        let bob_wall = BimElement::Wall {
            id: 6,
            name: "Bob East Wall".into(),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::new(10_000.0, 0.0),
            end: Vec2d::new(10_000.0, 8_000.0),
            thickness_mm: 240.0,
            height_mm: 3_300.0,
            base_offset_mm: 0.0,
            justification: WallJustification::Center,
            exterior_side_left: true,
            material: "Concrete".into(),
        };
        let bob_opening = BimElement::Opening {
            id: 7,
            name: "Bob East Window".into(),
            host_wall_id: 6,
            opening_kind: OpeningKind::Window,
            offset_along_mm: 4_000.0,
            width_mm: 1_600.0,
            height_mm: 1_400.0,
            sill_height_mm: 900.0,
            swing_positive: true,
        };
        let bob_res = client
            .send(
                &pid,
                &SendRequest::new(
                    "bob",
                    base_rev,
                    vec![Op::Batch {
                        ops: vec![
                            Op::AddElement { element: bob_wall },
                            Op::Batch {
                                ops: vec![
                                    Op::AddElement {
                                        element: bob_opening,
                                    },
                                    Op::SetSelection { ids: vec![6, 7] },
                                ],
                            },
                        ],
                    }],
                    true,
                ),
            )
            .unwrap();
        assert!(bob_res.rebased);
        let mapped_wall_id = *bob_res.id_remap.get(&6).expect("Wall #6 must be remapped");
        assert_eq!(mapped_wall_id, 8);
        assert!(!bob_res.id_remap.contains_key(&7));

        let snap = client.fetch_snapshot(&pid).unwrap();
        assert_eq!(snap.elements.len(), 8); // 5 base + 3 new surviving elements (#6, #7, #8)
        assert!(matches!(
            snap.elements.get(&6),
            Some(BimElement::Column { .. })
        ));
        assert!(matches!(
            snap.elements.get(&8),
            Some(BimElement::Wall { .. })
        ));
        match snap.elements.get(&7) {
            Some(BimElement::Opening {
                id, host_wall_id, ..
            }) => {
                assert_eq!(*id, 7);
                assert_eq!(*host_wall_id, 8);
                assert_ne!(*id, *host_wall_id);
            }
            other => panic!("expected Opening #7, got {other:?}"),
        }
        assert_eq!(snap.active_selection, vec![8, 7]);

        // Duplicate creation in one batch must be rejected
        let dup_col = BimElement::Column {
            id: 50,
            name: "Dup".into(),
            story_id: 1,
            layer: "Columns".into(),
            center: Vec2d::new(0.0, 0.0),
            width_mm: 200.0,
            depth_mm: 200.0,
            height_mm: 3_000.0,
            circular: false,
            material: "Steel".into(),
        };
        assert!(matches!(
            client.send(
                &pid,
                &SendRequest::new(
                    "bob",
                    snap.revision,
                    vec![
                        Op::AddElement {
                            element: dup_col.clone()
                        },
                        Op::AddElement { element: dup_col },
                    ],
                    true,
                ),
            ),
            Err(TeamworkError::BadRequest(_))
        ));

        // Replacing a hosted Wall with a Column via UpdateElement must be rejected by final host-graph validation
        client.reserve(&pid, "alice", &[8]).unwrap();
        let illegal_replace = BimElement::Column {
            id: 8,
            name: "Illegal Wall Replacement".into(),
            story_id: 1,
            layer: "Columns".into(),
            center: Vec2d::new(10_000.0, 4_000.0),
            width_mm: 300.0,
            depth_mm: 300.0,
            height_mm: 3_300.0,
            circular: false,
            material: "Concrete".into(),
        };
        assert!(client
            .send(
                &pid,
                &SendRequest::new(
                    "alice",
                    snap.revision,
                    vec![Op::UpdateElement {
                        element: illegal_replace
                    }],
                    true,
                ),
            )
            .is_err());

        server.shutdown();
        pid
    };

    // Reopen store and verify all 8 elements and changelog survive cleanly
    let store_reopened = crate::TeamworkStore::open(&dir.path).unwrap();
    let snap2 = store_reopened.snapshot(&pid).unwrap();
    assert_eq!(snap2.elements.len(), 8);
    let rx = store_reopened.receive(&pid, base_rev).unwrap();
    assert_eq!(rx.changes.len(), 2);
}

#[test]
fn c02_and_c03_fault_injection_atomic_replace_and_wal_recovery() {
    use crate::store::{set_injected_fault, write_atomic_bytes, FaultPoint, TeamworkStore};

    let dir = TempTeamworkDir::new("c02-c03-durability");

    // 1. C03: Failed atomic replacement preserves sentinel destination and cleans up own temp file
    let sentinel_path = dir.path.join("sentinel.json");
    write_atomic_bytes(&sentinel_path, b"GOOD_SENTINEL_V1").unwrap();
    assert_eq!(fs::read(&sentinel_path).unwrap(), b"GOOD_SENTINEL_V1");

    for fp in [
        FaultPoint::AtomicWrite,
        FaultPoint::AtomicSync,
        FaultPoint::AtomicReplace,
    ] {
        set_injected_fault(Some(fp));
        let res = write_atomic_bytes(&sentinel_path, b"CORRUPT_ATTEMPT");
        set_injected_fault(None);
        assert!(res.is_err(), "expected error at {fp:?}");
        assert_eq!(
            fs::read(&sentinel_path).unwrap(),
            b"GOOD_SENTINEL_V1",
            "sentinel clobbered on {fp:?}"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir.path)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.contains(".sentinel.json.tmp-"))
            })
            .collect();
        assert!(leftovers.is_empty(), "temp file leaked on {fp:?}");
    }

    // Two concurrent writers targeting the same file never delete each other's output
    let shared_target = dir.path.join("concurrent.json");
    write_atomic_bytes(&shared_target, b"INIT").unwrap();
    let mut writers = Vec::new();
    for w in 0..2 {
        let p = shared_target.clone();
        writers.push(thread::spawn(move || {
            let payload = if w == 0 {
                b"WRITER_ALPHA_COMPLETE".as_slice()
            } else {
                b"WRITER_BETA_COMPLETE".as_slice()
            };
            for _ in 0..25 {
                write_atomic_bytes(&p, payload).unwrap();
            }
        }));
    }
    for w in writers {
        w.join().unwrap();
    }
    let final_bytes = fs::read(&shared_target).unwrap();
    assert!(
        final_bytes == b"WRITER_ALPHA_COMPLETE" || final_bytes == b"WRITER_BETA_COMPLETE",
        "unexpected concurrent contents: {:?}",
        String::from_utf8_lossy(&final_bytes)
    );

    // 2. C02: Fault injection across every write/sync/commit step keeps memory and reopened store identical
    let store_dir = dir.path.join("store");
    let store = TeamworkStore::open(&store_dir).unwrap();
    let doc = build_teamwork_fixture_doc();
    let base_rev = doc.revision;
    let pid = store
        .publish_project(Some("durable-proj".into()), doc.clone())
        .unwrap()
        .project_id;

    // Reserve failure leaves live reservations empty
    set_injected_fault(Some(FaultPoint::CommitReplace));
    assert!(store
        .reserve(
            &pid,
            crate::ReserveRequest {
                user: "alice".into(),
                element_ids: vec![4],
            },
        )
        .is_err());
    set_injected_fault(None);
    assert!(store.snapshot(&pid).unwrap().reservations.is_empty());

    // Now reserve succeeds
    store
        .reserve(
            &pid,
            crate::ReserveRequest {
                user: "alice".into(),
                element_ids: vec![4],
            },
        )
        .unwrap();

    let mut updated_col = doc.elements.get(&4).unwrap().clone();
    if let BimElement::Column { height_mm, .. } = &mut updated_col {
        *height_mm = 4_100.0;
    }

    for fp in [
        FaultPoint::AtomicWrite,
        FaultPoint::AtomicSync,
        FaultPoint::ChangelogWrite,
        FaultPoint::ChangelogSync,
        FaultPoint::CommitReplace,
    ] {
        set_injected_fault(Some(fp));
        let err = store.send(
            &pid,
            SendRequest::new(
                "alice",
                base_rev,
                vec![Op::UpdateElement {
                    element: updated_col.clone(),
                }],
                true,
            ),
        );
        set_injected_fault(None);
        assert!(err.is_err(), "expected send failure at {fp:?}");

        // Live memory must still be at base_rev with Alice's lock intact!
        let live_snap = store.snapshot(&pid).unwrap();
        assert_eq!(live_snap.revision, base_rev);
        assert_eq!(
            live_snap.reservations.get(&4).map(String::as_str),
            Some("alice")
        );
        assert!(store.receive(&pid, base_rev).unwrap().changes.is_empty());

        // Reopened store must ALSO agree on base_rev and Alice's lock!
        let reopened = TeamworkStore::open(&store_dir).unwrap();
        let disk_snap = reopened.snapshot(&pid).unwrap();
        assert_eq!(disk_snap.revision, base_rev);
        assert_eq!(
            disk_snap.reservations.get(&4).map(String::as_str),
            Some("alice")
        );
        assert!(reopened.receive(&pid, base_rev).unwrap().changes.is_empty());
    }

    // Now let send succeed cleanly (`rev = base_rev + 1`)
    let committed = store
        .send(
            &pid,
            SendRequest::new(
                "alice",
                base_rev,
                vec![Op::UpdateElement {
                    element: updated_col,
                }],
                false,
            ),
        )
        .unwrap();
    assert_eq!(committed.revision, base_rev + 1);
    drop(store);

    // 3. Simulate external crash leaving older snapshot `base_rev` with complete `base_rev + 1` WAL line
    // AND a truncated partial tail line for `base_rev + 2`: reload must truncate tail and replay `base_rev + 1`!
    let pdir = store_dir.join(&pid);
    let _ = fs::remove_file(pdir.join(".teamwork-commit.json"));
    let mut stale_doc = doc.clone();
    stale_doc
        .save_atomic(&pdir.join("snapshot.mrarch.json"))
        .unwrap();
    {
        let mut log_f = fs::OpenOptions::new()
            .append(true)
            .open(pdir.join("changelog.jsonl"))
            .unwrap();
        log_f
            .write_all(b"{\"revision\":999,\"incomplete_tail")
            .unwrap();
    }

    let recovered = TeamworkStore::open(&store_dir).unwrap();
    let rec_snap = recovered.snapshot(&pid).unwrap();
    assert_eq!(rec_snap.revision, base_rev + 1);
    if let BimElement::Column { height_mm, .. } = rec_snap.elements.get(&4).unwrap() {
        assert!((*height_mm - 4_100.0).abs() < 1e-6);
    } else {
        panic!("expected replayed Column #4");
    }

    // 4. Interior changelog gap (`base_rev + 1` followed by `base_rev + 3`) must be rejected on open!
    let bad_dir = dir.path.join("bad-gap-store");
    fs::create_dir_all(bad_dir.join("gap")).unwrap();
    doc.clone()
        .save_atomic(&bad_dir.join("gap/snapshot.mrarch.json"))
        .unwrap();
    let gap_entry = crate::ChangeLogEntry {
        revision: base_rev + 2, // skips `base_rev + 1`!
        base_revision: base_rev + 1,
        rebased: false,
        user: "alice".into(),
        timestamp_unix_ms: 0,
        ops: vec![Op::SetSelection { ids: vec![1] }],
        delta_report: doc.build_report(vec![], vec![], vec![]),
    };
    let mut gap_line = serde_json::to_vec(&gap_entry).unwrap();
    gap_line.push(b'\n');
    fs::write(bad_dir.join("gap/changelog.jsonl"), gap_line).unwrap();
    assert!(TeamworkStore::open(&bad_dir).is_err());
}

#[test]
fn c04_case_insensitive_project_keys_and_reserved_device_names() {
    let dir = TempTeamworkDir::new("c04-case-and-devices");
    let store = crate::TeamworkStore::open(&dir.path).unwrap();
    let doc = build_teamwork_fixture_doc();

    // Windows reserved device names rejected case-insensitively
    for dev in [
        "CON", "con", "Prn", "AUX", "nul", "COM1", "com9", "LPT1", "lpt9",
    ] {
        assert!(
            matches!(
                store.publish_project(Some(dev.into()), doc.clone()),
                Err(TeamworkError::BadRequest(_))
            ),
            "expected reserved device name '{dev}' to be rejected"
        );
    }

    // Publish `Atrium`, mutate it, then attempt `atrium` -> rejected without clobbering!
    let pub_resp = store
        .publish_project(Some("Atrium".into()), doc.clone())
        .unwrap();
    assert_eq!(pub_resp.project_id, "Atrium");

    store
        .reserve(
            "ATRIUM",
            crate::ReserveRequest {
                user: "alice".into(),
                element_ids: vec![4],
            },
        )
        .unwrap();

    assert!(matches!(
        store.publish_project(Some("atrium".into()), doc.clone()),
        Err(TeamworkError::BadRequest(_))
    ));
    // Original reservation on `Atrium` is untouched and lookup is case-consistent
    let joined = store.join("atrium", "bob").unwrap();
    assert_eq!(
        joined.reservations.get(&4).map(String::as_str),
        Some("alice")
    );

    // Pre-existing unclaimed directory `PROJ-1` is skipped by generated IDs and rejected on explicit collision
    fs::create_dir(dir.path.join("PROJ-1")).unwrap();
    assert!(matches!(
        store.publish_project(Some("proj-1".into()), doc.clone()),
        Err(TeamworkError::BadRequest(_))
    ));
    let auto_pub = store.publish_project(None, doc).unwrap();
    assert_ne!(auto_pub.project_id.to_ascii_lowercase(), "proj-1");
}

#[test]
fn c05_rehosting_opening_validates_both_old_and_proposed_wall_groups() {
    let dir = TempTeamworkDir::new("c05-rehost-groups");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());

    let mut doc = build_teamwork_fixture_doc();
    // Add a second Wall #10
    doc.apply_op(Op::AddElement {
        element: BimElement::Wall {
            id: 10,
            name: "North Wall".into(),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::new(0.0, 8_000.0),
            end: Vec2d::new(10_000.0, 8_000.0),
            thickness_mm: 240.0,
            height_mm: 3_300.0,
            base_offset_mm: 0.0,
            justification: WallJustification::Center,
            exterior_side_left: true,
            material: "Concrete".into(),
        },
    })
    .unwrap();
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    // Alice reserves Wall #1 (+ openings #2, #3); Bob reserves Wall #10
    client.reserve(&pid, "alice", &[1]).unwrap();
    client.reserve(&pid, "bob", &[10]).unwrap();

    // Reserve contention stays 409 ReservationConflict
    assert!(matches!(
        client.reserve(&pid, "alice", &[10]),
        Err(TeamworkError::ReservationConflict { .. })
    ));

    // Alice tries to rehost Window #2 onto Bob's Wall #10 -> 403 UnauthorizedReservation with Bob as conflicting owner!
    let mut rehosted_to_bob = doc.elements.get(&2).unwrap().clone();
    if let BimElement::Opening { host_wall_id, .. } = &mut rehosted_to_bob {
        *host_wall_id = 10;
    }
    let err = client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![Op::UpdateElement {
                    element: rehosted_to_bob.clone(),
                }],
                false,
            ),
        )
        .unwrap_err();
    match err {
        TeamworkError::UnauthorizedReservation { conflicts, .. } => {
            assert_eq!(conflicts.get(&10).map(String::as_str), Some("bob"));
        }
        other => panic!("expected 403 UnauthorizedReservation, got {other:?}"),
    }

    // Verify zero mutation to revision and locks
    let snap = client.fetch_snapshot(&pid).unwrap();
    assert_eq!(snap.revision, base_rev);
    assert_eq!(snap.reservations.get(&2).map(String::as_str), Some("alice"));
    assert_eq!(snap.reservations.get(&10).map(String::as_str), Some("bob"));

    // Bob releases Wall #10, leaving it unreserved -> Alice still gets 403 (unreserved target wall)!
    client.release(&pid, "bob", &[10]).unwrap();
    let err_unres = client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![Op::UpdateElement {
                    element: rehosted_to_bob.clone(),
                }],
                false,
            ),
        )
        .unwrap_err();
    match err_unres {
        TeamworkError::UnauthorizedReservation { unreserved_ids, .. } => {
            assert_eq!(unreserved_ids, vec![10]);
        }
        other => panic!("expected unreserved Wall #10 error, got {other:?}"),
    }

    // Once Alice reserves Wall #10 as well, rehosting succeeds and keeps groups intact
    client.reserve(&pid, "alice", &[10]).unwrap();
    let ok = client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![Op::UpdateElement {
                    element: rehosted_to_bob,
                }],
                false,
            ),
        )
        .unwrap();
    assert_eq!(ok.revision, base_rev + 1);
    assert_eq!(ok.reservations.get(&10).map(String::as_str), Some("alice"));
    assert_eq!(ok.reservations.get(&2).map(String::as_str), Some("alice"));

    server.shutdown();
}

#[test]
fn c06_concurrent_stories_compare_full_definitions_and_remap_add_and_update() {
    use mrarch_core::Story;

    let dir = TempTeamworkDir::new("c06-story-remap");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir.path).unwrap();
    let client = TeamworkClient::from_addr(server.addr());

    let doc = build_teamwork_fixture_doc();
    let base_rev = doc.revision;
    let pid = client.publish_project(&doc).unwrap().project_id;

    // Alice adds Story #2 named "Level 2" at 3300 mm
    client
        .send(
            &pid,
            &SendRequest::new(
                "alice",
                base_rev,
                vec![Op::AddStory {
                    story: Story {
                        id: 2,
                        name: "Level 2".into(),
                        elevation_mm: 3_300.0,
                        height_mm: 3_300.0,
                    },
                }],
                true,
            ),
        )
        .unwrap();

    // From stale base_rev, Bob adds Story #2 ALSO named "Level 2" but at 4200 mm,
    // adds Column #6 on Story #2, AND subsequently updates Column #6 on Story #2!
    let bob_col = BimElement::Column {
        id: 6,
        name: "Bob Mezzanine Column".into(),
        story_id: 2,
        layer: "Columns".into(),
        center: Vec2d::new(1_000.0, 1_000.0),
        width_mm: 300.0,
        depth_mm: 300.0,
        height_mm: 3_000.0,
        circular: false,
        material: "Steel".into(),
    };
    let mut bob_col_updated = bob_col.clone();
    if let BimElement::Column { height_mm, .. } = &mut bob_col_updated {
        *height_mm = 3_600.0;
    }

    client
        .send(
            &pid,
            &SendRequest::new(
                "bob",
                base_rev,
                vec![
                    Op::AddStory {
                        story: Story {
                            id: 2,
                            name: "Level 2".into(),
                            elevation_mm: 4_200.0,
                            height_mm: 3_300.0,
                        },
                    },
                    Op::AddElement { element: bob_col },
                    Op::UpdateElement {
                        element: bob_col_updated,
                    },
                ],
                true,
            ),
        )
        .unwrap();

    let snap = client.fetch_snapshot(&pid).unwrap();
    // Alice's Story #2 must still be at 3300 mm, while Bob's Story was remapped to #3 at 4200 mm!
    assert!((snap.stories.get(&2).unwrap().elevation_mm - 3_300.0).abs() < 1e-6);
    assert!((snap.stories.get(&3).unwrap().elevation_mm - 4_200.0).abs() < 1e-6);
    match snap.elements.get(&6).unwrap() {
        BimElement::Column {
            story_id,
            height_mm,
            ..
        } => {
            assert_eq!(
                *story_id, 3,
                "UpdateElement must preserve remapped story_id"
            );
            assert!((*height_mm - 3_600.0).abs() < 1e-6);
        }
        other => panic!("expected Column #6, got {other:?}"),
    }

    // Identical full Story definition deduplicates without allocating a 4th story
    client
        .send(
            &pid,
            &SendRequest::new(
                "carol",
                base_rev,
                vec![Op::AddStory {
                    story: Story {
                        id: 2,
                        name: "Level 2".into(),
                        elevation_mm: 3_300.0,
                        height_mm: 3_300.0,
                    },
                }],
                true,
            ),
        )
        .unwrap();
    assert_eq!(client.fetch_snapshot(&pid).unwrap().stories.len(), 3);

    server.shutdown();
}

#[test]
fn c08_wait_and_shutdown_from_separate_threads_never_deadlock() {
    use std::sync::Arc;

    // Order A: wait() entered first on background thread, then shutdown() called with zero traffic
    for bind_spec in ["127.0.0.1:0", "0.0.0.0:0"] {
        let dir = TempTeamworkDir::new("c08-wait-then-shutdown");
        let server = Arc::new(TeamworkServer::bind(bind_spec, &dir.path).unwrap());
        let s_wait = Arc::clone(&server);
        let waiter = thread::spawn(move || {
            s_wait.wait();
        });
        thread::sleep(Duration::from_millis(20));
        let t0 = std::time::Instant::now();
        server.shutdown();
        waiter.join().unwrap();
        assert!(t0.elapsed() < Duration::from_secs(1));
    }

    // Order B: shutdown() first, then wait(), plus optional IPv6 wildcard if supported by host OS
    let dir2 = TempTeamworkDir::new("c08-shutdown-then-wait");
    let server2 = Arc::new(TeamworkServer::bind("127.0.0.1:0", &dir2.path).unwrap());
    server2.shutdown();
    server2.wait();

    if let Ok(v6_srv) = TeamworkServer::bind("[::]:0", &dir2.path) {
        let v6_srv = Arc::new(v6_srv);
        let v6_wait = Arc::clone(&v6_srv);
        let h = thread::spawn(move || v6_wait.wait());
        thread::sleep(Duration::from_millis(15));
        v6_srv.shutdown();
        h.join().unwrap();
    }
}

#[test]
fn c09_bounded_http_metadata_client_ipv6_localhost_error_mapping_and_worker_cap() {
    use crate::http::{read_http_request_from, MAX_HEADER_BYTES};
    use std::io::BufRead;

    struct InstrumentedRepeater {
        prefix: Vec<u8>,
        fill_byte: u8,
        total_len: usize,
        pos: usize,
        consumed: usize,
    }

    impl Read for InstrumentedRepeater {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = {
                let avail = self.fill_buf()?;
                let take = avail.len().min(buf.len());
                buf[..take].copy_from_slice(&avail[..take]);
                take
            };
            self.consume(n);
            Ok(n)
        }
    }

    impl BufRead for InstrumentedRepeater {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            if self.pos >= self.total_len {
                return Ok(&[]);
            }
            if self.pos < self.prefix.len() {
                return Ok(&self.prefix[self.pos..]);
            }
            const BLOCK: [u8; 4096] = [b'A'; 4096];
            debug_assert_eq!(self.fill_byte, b'A');
            let rem = (self.total_len - self.pos).min(BLOCK.len());
            Ok(&BLOCK[..rem])
        }

        fn consume(&mut self, amt: usize) {
            self.pos += amt;
            self.consumed += amt;
        }
    }

    // 1. 50 MiB header line without '\n' must stop immediately at MAX_HEADER_BYTES + 1!
    let mut huge_hdr = InstrumentedRepeater {
        prefix: b"GET /health HTTP/1.1\r\nX-Flood: ".to_vec(),
        fill_byte: b'A',
        total_len: 50 * 1024 * 1024,
        pos: 0,
        consumed: 0,
    };
    assert!(read_http_request_from(&mut huge_hdr).is_err());
    assert!(
        huge_hdr.consumed <= MAX_HEADER_BYTES + 1,
        "consumed {} bytes > MAX_HEADER_BYTES + 1",
        huge_hdr.consumed
    );

    // 2. Huge chunk-size extension line without '\n' stops at 4 KiB + 1!
    let chunk_prefix =
        b"POST /health HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4;ext=".to_vec();
    let prefix_len = chunk_prefix.len();
    let mut huge_chunk = InstrumentedRepeater {
        prefix: chunk_prefix,
        fill_byte: b'A',
        total_len: 20 * 1024 * 1024,
        pos: 0,
        consumed: 0,
    };
    assert!(read_http_request_from(&mut huge_chunk).is_err());
    assert!(huge_chunk.consumed <= prefix_len + 4097);

    // 3. Repeated headers combine with ", " and incomplete header framing (missing final CRLF) is rejected
    let valid_multi = b"GET /health HTTP/1.1\r\nX-Tag: alpha\r\nX-Tag: beta\r\n\r\n";
    let parsed = read_http_request_from(&mut &valid_multi[..]).unwrap();
    assert_eq!(
        parsed.headers.get("x-tag").map(String::as_str),
        Some("alpha, beta")
    );
    let truncated_hdr = b"GET /health HTTP/1.1\r\nHost: localhost\r\n";
    assert!(read_http_request_from(&mut &truncated_hdr[..]).is_err());

    // 4. Portless bracketed IPv6 URLs parse cleanly to `[::1]:80`
    let ipv6_client = TeamworkClient::new("http://[::1]").unwrap();
    assert_eq!(ipv6_client.host_authority(), "[::1]:80");
    let ipv6_port_client = TeamworkClient::new("http://[::1]:7878/sub").unwrap();
    assert_eq!(ipv6_port_client.host_authority(), "[::1]:7878");
    assert!(TeamworkClient::new("http://[::1").is_err());

    // 5. `http://localhost:<port>` connects cleanly to IPv4-only listener (falling back past `[::1]`),
    // ProjectNotFound Display is not double-wrapped, ElementNotFound maps cleanly, and worker cap holds!
    let dir = TempTeamworkDir::new("c09-live");
    let server =
        TeamworkServer::bind_with_options("127.0.0.1:0", &dir.path, 3, Duration::from_secs(5))
            .unwrap();
    let port = server.addr().port();
    let localhost_client = TeamworkClient::new(format!("http://localhost:{port}"))
        .unwrap()
        .with_timeout(Duration::from_secs(3));
    assert_eq!(localhost_client.health().unwrap().status, "ok");

    let missing_err = localhost_client.join("missing", "alice").unwrap_err();
    match &missing_err {
        TeamworkError::ProjectNotFound(id) => assert_eq!(id, "missing"),
        other => panic!("expected ProjectNotFound, got {other:?}"),
    }
    assert_eq!(missing_err.to_string(), "Project 'missing' not found");

    let pid = localhost_client
        .publish_project(&build_teamwork_fixture_doc())
        .unwrap()
        .project_id;
    let elem_err = localhost_client.reserve(&pid, "alice", &[999]).unwrap_err();
    assert!(
        matches!(elem_err, TeamworkError::ElementNotFound(999)),
        "expected ElementNotFound(999), got {elem_err:?}"
    );

    // Burst 12 concurrent requests against `max_workers = 3`
    let mut handles = Vec::new();
    for _ in 0..12 {
        let c = TeamworkClient::from_addr(server.addr());
        handles.push(thread::spawn(move || {
            assert_eq!(c.health().unwrap().status, "ok");
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert!(
        server.peak_workers() <= 3,
        "peak_workers {} exceeded cap 3",
        server.peak_workers()
    );

    server.shutdown();
}
