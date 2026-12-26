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
