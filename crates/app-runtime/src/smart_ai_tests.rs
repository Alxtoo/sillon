use super::*;

fn decode(value: Value, aliases: &Aliases) -> Result<Option<SmartPlaylist>, Error> {
    serde_json::from_value::<Reply>(value)
        .map_err(|_| Error::Invalid)?
        .propose(
            SmartPlaylist::default(),
            aliases,
            &PromptNames::default(),
            &[],
        )
}
#[test]
fn playlist_ai_validates_wire_and_every_rule_against_local_bounds() {
    let aliases = Aliases::new(&[("PLtest".into(), "Road trip".into())], true, "");
    let predicates = [
        json!({"all":[{"any":[{"artist_is":"A"},{"artist_is":"B"}]}]}),
        json!({"liked":true}),
        json!({"library_song":false}),
        json!({"in_playlist":"p1"}),
        json!({"outside_playlist":"p1"}),
        json!({"artist_is_not":"Artist"}),
        json!({"artist_contains":"x"}),
        json!({"title_contains":"x"}),
        json!({"title_not_contains":"x"}),
        json!({"album_is":"Album"}),
        json!({"album_contains":"x"}),
        json!({"longer_than_seconds":0}),
        json!({"shorter_than_seconds":86400}),
        json!({"plays_at_least":0}),
        json!({"plays_at_most":100000}),
        json!({"plays_exactly":3}),
        json!({"skips_at_least":0}),
        json!({"skips_at_most":2}),
        json!({"played_within_days":3650}),
        json!({"not_played_within_days":30}),
        json!({"never_played":true}),
    ];
    let edits: Vec<_> = predicates
        .iter()
        .map(|rule| json!({"require":rule}))
        .collect();
    let result = decode(json!({"version":1,"edits":edits}), &aliases)
        .unwrap()
        .unwrap();
    assert_eq!(result.root.items.len(), predicates.len());
    let bad_nodes = [
        json!({"genre":"rock"}),
        json!({"any":[]}),
        json!({"in_playlist":"PLtest"}),
        json!({"in_playlist":"p01"}),
        json!({"in_playlist":"p2"}),
        json!({"artist_is":" "}),
        json!({"artist_is":"x".repeat(201)}),
        json!({"played_within_days":3651}),
        json!({"shorter_than_seconds":86401}),
        json!({"skips_at_most":100001}),
        json!({"liked":1}),
        json!({"never_played":false}),
        json!({"liked":true,"extra":1}),
        json!({"any":vec![json!({"liked":true});51]}),
        json!({"any":[{"any":[{"any":[{"any":[{"liked":false}]}]}]}]}),
    ];
    for node in bad_nodes {
        assert_eq!(
            decode(json!({"version":1,"edits":[{"require":node}]}), &aliases),
            Err(Error::Invalid)
        );
    }
    for body in [
        json!({"version":2,"edits":[{"limit":1}]}),
        json!({"version":1,"edits":[]}),
        json!({"version":1,"edits":[{"limit":0}]}),
        json!({"version":1,"edits":[{"limit":1},{"limit":1}]}),
        json!({"version":1,"edits":[{"sort":"bpm"}]}),
        json!({"version":1,"edits":[{"unsupported":"play"}]}),
        json!({"version":1,"edits":[{"unsupported":"vocabulary"},{"limit":1}]}),
        json!({"extra":false,"version":1,"edits":[{"limit":1}]}),
        json!({"version":1,"edits":[{"require":{"liked":true},"limit":3}]}),
    ] {
        assert_eq!(decode(body, &aliases), Err(Error::Invalid));
    }
    assert_eq!(
        decode(
            json!({"version":1,"edits":[{"unsupported":"ambiguous"}]}),
            &aliases
        ),
        Ok(None)
    );
    assert!(unsupported_prompt("happy upbeat songs at 120 BPM"));
}

#[test]
fn playlist_ai_distinguishes_named_metadata_from_inferred_music_attributes() {
    for prompt in [
        r#"Require artist to be exactly "Energy"."#,
        "Title contains 'Mood'",
        "Album is ‘High Energy’",
        "Use the playlist named “Upbeat and Energy”",
        "Artist is Energy",
        "Songs by Energy",
        "Title contains: Mood",
        "Title contains High Energy",
        "Songs by The Upbeat Orchestra",
        r#"Liked songs by "Alice" or "Energy", under 5 minutes."#,
        "Songs by ‘Alice’, ‘Mood’, or ‘High Energy’",
        r#"Songs by Alice OR "Energy""#,
        "Songs by Alice or Energy.",
        "title contains high energy",
        r#"Liked songs by either "Alice" or "Energy", under 5 minutes."#,
        "Songs by the upbeat orchestra and the energy ensemble",
        "Title contains Music for Mood",
        "Album contains songs of mood or music for energy",
        "Songs by Alice and energy under 5 minutes",
        "SONGS BY ALICE AND ENERGY UNDER 90 SECONDS",
        "Songs by Alice and bpm, under 5 minutes",
        "Artist is “BPM above 120, with high energy”",
        "Title contains 'don't sort by BPM' or 'mood is calm'",
        r#"Songs by artists named "Energy" or by "Mood""#,
        r#"Title contains "say \"yes\" to mood" or "tempo""#,
        "Title contains Under the Mood",
        "Title contains Mood Over Matter.",
        "Title contains Mood Over 100 Degrees.",
        "Title contains Alpha or Mood Over Matter.",
        "Songs by They Might Be Giants or Energy.",
        "Songs by Tempo limited to 25.",
        "Songs by Tempo capped at 25.",
        "Title contains Intro or This Is Their Energy.",
        "Title contains Moonlight under 5 minutes.",
        r#"Title contains "Moonlight under 120 BPM"."#,
        r#"Find songs by an artist named "High-Energy Artist"."#,
        "Title contains mood above suspicion.",
        r#"Songs by "Alice" or "BPM Around 120"."#,
        "Find songs by the High-Energy Orchestra.",
        r#"Find songs by "High-Energy Artists"."#,
        "Songs by Energy under 2.5min",
        "Songs by the upbeat group or energy 52",
        "Title contains 120 BPM or music for mood",
        "Liked songs from the playlist: energy",
        "Title contains Let the Music Set the Mood.",
        "Title contains Love Plus Energy.",
        r#"Title contains "Moonlight plus a tempo of roughly 120 BPM"."#,
        r#"Songs by the artist named "The Most Upbeat Artist"."#,
    ] {
        assert!(!unsupported_prompt(prompt), "{prompt}");
    }
    for prompt in [
        "happy upbeat songs at 120 BPM",
        "Sort by energy",
        "Sort these songs by energy",
        "Make a playlist: energy above average",
        "Infer the artist's mood",
        "Find songs with a ‘high energy’ mood",
        "Title contains 'Mood' and tempo exceeds 120",
        "Artist is Alice with high energy",
        r#"Artist is "Energy" and use only upbeat songs"#,
        "Find songs by artists known for high energy.",
        "Find songs by artists known for High Energy.",
        r#"Songs by "Alice" or "Energy" with a fast tempo"#,
        r#"Songs by "Alice" and BPM above 100"#,
        r#"Songs by "Alice" with "high energy""#,
        r#"Songs by "Alice" and BPM under 120"#,
        r#"Songs by "Alice" and bpm under 120"#,
        "Songs by Alice and energy under 5 percent",
        "Songs by Alice and BPM <= 120",
        "Songs by Alice and 120 BPM",
        "Songs by Alice or a band known for upbeat songs",
        "Songs by either Alice or Energy with an upbeat mood",
        "Artist is “BPM above 120” and mood is calm",
        "Filter for “BPM above 120, with high energy”",
        "Title contains Music for Mood; sort by energy",
        "Songs by either musicians celebrated for their high energy or Alice",
        "Songs by Alice and the BPM should be under 120",
        "Songs by Alice, 120bpm",
        "Make a playlist: high energy",
        "Songs by Alice and BPM: under 120",
        r#"Songs by "Alice" and BPM around 120."#,
        r#"Songs by "Alice" and make them upbeat."#,
        "Find songs by high-energy artists.",
        "Find songs by musicians playing upbeat music.",
        "Songs by Alice and a tempo of roughly 110.",
        "Songs by Alice and give them an upbeat feel.",
        "Songs by Alice and energy above usual.",
        "Songs by Alice and increase tempo.",
        "Title contains Moonlight under 120 BPM.",
        "Title contains Moonlight at 120 beats per minute.",
        "For songs whose title contains Moonlight use a maximum BPM of 120.",
        r#"Title contains "Moonlight" and energy above usual."#,
        r#"Title contains "Moonlight" and energy higher than what I normally play."#,
        "Find songs by a high-energy artist.",
        r#"Title contains "Mood Over Matter" and tempo over 120."#,
        "Title contains Moonlight plus a tempo of roughly 120 BPM.",
        "Title contains Moonlight plus a minimum tempo of 110.",
        "Find songs by the most upbeat artist.",
        "Find songs by the least upbeat band.",
    ] {
        assert!(unsupported_prompt(prompt), "{prompt}");
    }
}

#[test]
fn playlist_ai_checks_named_music_terms_against_the_typed_proposal() {
    let playlists = vec![("PLtest".into(), "High Energy".into())];
    let aliases = Aliases::new(&playlists, true, "");
    let check = |prompt, edits: Value, draft: SmartPlaylist| match serde_json::from_value::<Reply>(
        json!({"version":1,"edits":edits}),
    )
    .unwrap()
    .propose(draft, &aliases, &prompt_names(prompt).unwrap(), &playlists)
    {
        Ok(Some(_)) => true,
        Err(Error::Invalid) => false,
        _ => panic!("unexpected result for {prompt}"),
    };
    for (prompt, edit, accepted) in [
        ("Songs by Energy", json!({"require":{"liked":true}}), false),
        (
            "Songs by Energy",
            json!({"require":{"album_is":"Energy"}}),
            false,
        ),
        ("Songs by Energy", json!({"name":"Energy"}), false),
        (
            r#"Songs by "Missing Energy""#,
            json!({"require":{"artist_is":"Other Energy"}}),
            false,
        ),
        (
            r#"Songs by "Missing Energy""#,
            json!({"require":{"artist_is":"MISSING ENERGY"}}),
            true,
        ),
        (
            "Songs by Energy",
            json!({"require":{"any":[{"artist_is":"ENERGY"},{"artist_is":"Alice"}]}}),
            false,
        ),
        (
            "Artist name is Energy",
            json!({"require":{"artist_is":"Energy"}}),
            true,
        ),
        (
            "Title contains Mood Over Matter",
            json!({"require":{"title_contains":"Mood Over Matter"}}),
            true,
        ),
        (
            "Album is High Energy",
            json!({"require":{"album_is":"High Energy"}}),
            true,
        ),
        (
            "Use the playlist named High Energy",
            json!({"require":{"in_playlist":"p1"}}),
            true,
        ),
        (
            "Use the playlist named High Energy",
            json!({"name":"High Energy"}),
            false,
        ),
        (
            "Create a playlist named High Energy",
            json!({"name":"High Energy"}),
            true,
        ),
    ] {
        assert_eq!(
            check(prompt, json!([edit]), SmartPlaylist::default()),
            accepted,
            "{prompt}"
        );
    }
    let draft = SmartPlaylist {
        name: "High Energy".into(),
        ..SmartPlaylist::default()
    };
    assert!(check(
        "Rename the playlist named High Energy to Quiet",
        json!([{"name":"Quiet"}]),
        draft
    ));
}

async fn loopback_edit(
    draft: &SmartPlaylist,
    prompt: &str,
    edits: Value,
) -> Result<SmartPlaylist, Error> {
    use crate::dj_prompts::tests::{config, envelope, mock};
    let names = prompt_names(prompt).expect("expected a supported prompt");
    let playlists = [("PLtest".into(), "High Energy".into())];
    let aliases = Aliases::new(&playlists, true, "");
    let context = aliases.context(draft, &playlists, false, "")?;
    let body = envelope(&json!({"version":1,"edits":edits}).to_string());
    let (url, capture, server) = mock("200 OK", "", body, std::time::Duration::ZERO);
    let result = crate::ai::Service::default()
        .request_schema_context(&config(url), task(), prompt, context, |reply: Reply| {
            reply.propose(draft.clone(), &aliases, &names, &playlists)
        })
        .await;
    server.join().unwrap();
    assert!(
        capture
            .recv()
            .unwrap()
            .starts_with("POST /v1/chat/completions ")
    );
    result.map(|rules| rules.expect("a require, limit or name edit must return a typed draft"))
}

#[tokio::test]
async fn playlist_ai_requires_every_named_alternative_with_its_operator() {
    let draft = SmartPlaylist::default();
    let a = json!({"artist_is":"Alice"});
    let b = json!({"artist_is":"Energy"});
    let c = json!({"artist_is":"Charlie"});
    let prompt = r#"Songs by “Alice”, Energy, or "Charlie"."#;
    let all_three = json!({"any":[a,b,c]});
    for wrong in [
        json!({"all":[a,b,c]}),
        json!({"any":[a,b]}),
        json!({"any":[a,b,{"artist_contains":"Charlie"}]}),
        json!({"any":[a,b,{"artist_is_not":"Charlie"}]}),
        json!({"any":[a,b,c,{"liked":true}]}),
        json!({"all":[all_three,{"artist_is_not":"Alice"}]}),
    ] {
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"require":wrong}])).await,
            Err(Error::Invalid),
            "{wrong}"
        );
    }
    let good = loopback_edit(&draft, prompt, json!([{"require":all_three}]))
        .await
        .unwrap();
    assert!(
        matches!(&good.root.items[..], [Node::Group(g)] if g.mode == Mode::Any && g.items.len() == 3)
    );
    for (prompt, correct, wrong) in [
        (
            "Artist is not Energy.",
            json!({"artist_is_not":"Energy"}),
            b.clone(),
        ),
        (
            "Artist isn't Energy.",
            json!({"artist_is_not":"Energy"}),
            b.clone(),
        ),
        (
            "Artist contains Energy.",
            json!({"artist_contains":"Energy"}),
            b.clone(),
        ),
        (
            "Title does not contain Mood.",
            json!({"title_not_contains":"Mood"}),
            json!({"title_contains":"Mood"}),
        ),
        (
            "Songs outside the playlist named High Energy.",
            json!({"outside_playlist":"p1"}),
            json!({"in_playlist":"p1"}),
        ),
        (
            "Album contains Moon Glow.",
            json!({"album_contains":"Moon Glow"}),
            json!({"album_is":"Moon Glow"}),
        ),
        (
            "Songs by Alice and Energy.",
            json!({"all":[a,b]}),
            json!({"any":[a,b]}),
        ),
        (
            "Songs by either Alice or Energy.",
            json!({"any":[a,b]}),
            a.clone(),
        ),
        (
            "Artist is Alice or title contains Energy.",
            json!({"any":[a,{"title_contains":"Energy"}]}),
            json!({"all":[a,{"title_contains":"Energy"}]}),
        ),
        (
            "Exclude songs by Alice or Energy.",
            json!({"all":[{"artist_is_not":"Alice"},{"artist_is_not":"Energy"}]}),
            json!({"any":[{"artist_is_not":"Alice"},{"artist_is_not":"Energy"}]}),
        ),
        (
            "Artist is not Alice or artist is not Energy.",
            json!({"any":[{"artist_is_not":"Alice"},{"artist_is_not":"Energy"}]}),
            json!({"all":[{"artist_is_not":"Alice"},{"artist_is_not":"Energy"}]}),
        ),
        (
            r#"Title contains "say \"yes\" to mood"."#,
            json!({"title_contains":"say \"yes\" to mood"}),
            json!({"title_contains":"mood"}),
        ),
        (
            "Title contains Let the Music Set the Mood.",
            json!({"title_contains":"Let the Music Set the Mood"}),
            json!({"title_contains":"Mood"}),
        ),
        (
            "Title contains To Be Loved.",
            json!({"title_contains":"To Be Loved"}),
            json!({"title_contains":"Loved"}),
        ),
        (
            "Album is Both Sides Now.",
            json!({"album_is":"Both Sides Now"}),
            json!({"album_is":"Sides Now"}),
        ),
        (
            "Title contains Love Plus Energy.",
            json!({"title_contains":"Love Plus Energy"}),
            json!({"title_contains":"Love"}),
        ),
    ] {
        assert!(
            loopback_edit(&draft, prompt, json!([{"require":correct}]))
                .await
                .is_ok(),
            "{prompt}"
        );
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"require":wrong}])).await,
            Err(Error::Invalid),
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_uses_the_requested_group_mode_and_keeps_both_branches_effective() {
    let draft = SmartPlaylist::default();
    let alice = json!({"artist_is":"Alice"});
    let energy = json!({"artist_is":"Energy"});
    let any = json!({"any":[alice,energy]});
    let all = json!({"all":[alice,energy]});
    for (prompt, correct, wrong) in [
        (
            r#"Add an OR group for these two artists: "Alice" and "Energy". Change the limit to 100."#,
            &any,
            &all,
        ),
        (
            r#"Add an AND group for artists: "Alice" or "Energy". Change the limit to 100."#,
            &all,
            &any,
        ),
        (
            r#"Create a playlist with an OR group for these two artists: "Alice" and "Energy". Limit to 100."#,
            &any,
            &all,
        ),
        (
            r#"Create a playlist with an AND group for these two artists: "Alice" and "Energy". Limit to 100."#,
            &all,
            &any,
        ),
        (
            r#"Create a playlist with an OR group for artist "Alice". Limit to 100."#,
            &alice,
            &any,
        ),
    ] {
        assert!(
            loopback_edit(&draft, prompt, json!([{"require":correct},{"limit":100}]))
                .await
                .is_ok(),
            "{prompt}"
        );
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"require":wrong},{"limit":100}])).await,
            Err(Error::Invalid),
            "{prompt}"
        );
    }
    let prompt = r#"Liked songs by either "Alice" or "Energy", under 5 minutes."#;
    let grouped = r#"Create a playlist with an OR group for these two artists: "Alice" and "Energy". Only include liked tracks under 5 minutes."#;
    let complete = json!([{"require":any},{"require":{"liked":true}},{"require":{"shorter_than_seconds":300}}]);
    assert!(loopback_edit(&draft, grouped, complete).await.is_ok());
    for (left, right, accepted) in [
        (alice.clone(), energy.clone(), true),
        (
            alice.clone(),
            json!({"all":[energy,{"liked":false}]}),
            false,
        ),
        (
            json!({"all":[alice,{"longer_than_seconds":400}]}),
            energy.clone(),
            false,
        ),
        (
            json!({"all":[alice,{"liked":true}]}),
            json!({"all":[{"liked":true},energy]}),
            true,
        ),
    ] {
        let edits = json!([{"require":{"liked":true}},{"require":{"any":[left,right]}},{"require":{"shorter_than_seconds":300}}]);
        assert_eq!(
            loopback_edit(&draft, prompt, edits.clone()).await.is_ok(),
            accepted,
            "{edits}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_list_separators_require_an_operand_or_a_complete_edit() {
    let or = r#"Create a playlist with an OR group for artists: "Alice", "Energy""#;
    let and = r#"Create a playlist with an AND group for artists: "Alice", "Energy""#;
    for prefix in [or, and] {
        for tail in [
            ", and",
            ", or",
            ", and. Limit to 100.",
            " and; sort by title.",
            ", and by. Limit to 100.",
            ", and then",
            ", and, limit to 100.",
            ", and and limit to 100.",
            ", and artist is. Limit to 100.",
            ", or limit to 100.",
            ", and change the limit to.",
        ] {
            let prompt = format!("{prefix}{tail}");
            assert!(prompt_names(&prompt).is_none(), "{prompt}");
        }
    }
    let pair = json!([{"artist_is":"Alice"},{"artist_is":"Energy"}]);
    let draft = SmartPlaylist::default();
    for (prefix, mode) in [(or, "any"), (and, "all")] {
        let prompt = format!("{prefix}, and artist is limit to 100.");
        if prompt_names(&prompt).is_some() {
            let missing_name = json!([{"require":{(mode):pair}},{"limit":100}]);
            assert_eq!(
                loopback_edit(&draft, &prompt, missing_name).await,
                Err(Error::Invalid)
            );
        }
        for (tail, edit) in [
            (", and limit to 100.", json!({"limit":100})),
            (", and then limit to 100.", json!({"limit":100})),
            (", and change the limit to 100.", json!({"limit":100})),
            (
                ", and set the sort to least played.",
                json!({"sort":"least_played"}),
            ),
        ] {
            let prompt = format!("{prefix}{tail}");
            let edits = json!([{"require":{(mode):pair}},edit]);
            assert!(
                loopback_edit(&draft, &prompt, edits).await.is_ok(),
                "{prompt}"
            );
        }
        let prompt = format!(r#"{prefix}, and "Other". Limit to 100."#);
        let three = json!([{"artist_is":"Alice"},{"artist_is":"Energy"},{"artist_is":"Other"}]);
        let edits = json!([{"require":{(mode):three}},{"limit":100}]);
        assert!(
            loopback_edit(&draft, &prompt, edits).await.is_ok(),
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_preserves_metadata_and_rules_outside_the_requested_edit() {
    let original = SmartPlaylist {
        name: "Original".into(),
        sort: Sort::MostPlayed,
        limit: Some(40),
        ..Default::default()
    };
    let rename = r#"Set the playlist name to "High Energy". Keep existing rules, sort, and limit."#;
    let name = json!({"name":"High Energy"});
    let unchanged = loopback_edit(&original, rename, json!([name]))
        .await
        .unwrap();
    assert_eq!(
        unchanged,
        SmartPlaylist {
            name: "High Energy".into(),
            ..original.clone()
        }
    );
    for extra in [
        json!({"sort":"least_played"}),
        json!({"limit":25}),
        json!({"require":{"liked":true}}),
    ] {
        assert_eq!(
            loopback_edit(&original, rename, json!([name, extra])).await,
            Err(Error::Invalid),
            "{extra}"
        );
    }
    let edits = json!([name,{"sort":"least_played"},{"limit":25}]);
    let requested = r#"Rename the playlist to "High Energy", sort least played and limit to 25."#;
    let revised = loopback_edit(&original, requested, edits).await.unwrap();
    assert_eq!(
        (revised.name.as_str(), revised.sort, revised.limit),
        ("High Energy", Sort::LeastPlayed, Some(25))
    );
    for extra in [
        json!({"name":"Unrequested"}),
        json!({"sort":"random"}),
        json!({"limit":1}),
    ] {
        assert_eq!(
            loopback_edit(
                &original,
                "Only liked songs.",
                json!([{"require":{"liked":true}},extra])
            )
            .await,
            Err(Error::Invalid)
        );
    }
}

#[tokio::test]
async fn playlist_ai_preserves_artist_overlaps_under_the_original_constraints() {
    let artists = [
        json!({"artist_is":"A"}),
        json!({"artist_is":"B"}),
        json!({"artist_is":"C"}),
    ];
    let any = json!({"any":artists});
    let prompt = "Liked songs by A, B, or C under 5 mins.";
    let liked = json!({"liked":true});
    let duration = json!({"shorter_than_seconds":300});
    let draft = SmartPlaylist::default();
    let distributed: Vec<_> = artists
        .iter()
        .map(|a| json!({"all":[duration, a, liked]}))
        .collect();
    assert!(
        loopback_edit(&draft, prompt, json!([{"require":{"any":distributed}}]))
            .await
            .is_ok()
    );
    // Forbid A+B without C. Singletons and the three-way collaboration still match.
    let loss = json!({"any":[{"artist_is_not":"A"},{"artist_is_not":"B"},artists[2]]});
    for extra in [
        loss,
        json!({"liked":false}),
        json!({"longer_than_seconds":350}),
    ] {
        assert_eq!(
            loopback_edit(
                &draft,
                prompt,
                json!([{"require":any},{"require":liked},
            {"require":duration},{"require":extra}])
            )
            .await,
            Err(Error::Invalid)
        );
    }
    let original = loopback_edit(
        &draft,
        "Exclude songs by A.",
        json!([{"require":{"artist_is_not":"A"}}]),
    )
    .await
    .unwrap();
    let possible =
        json!([{"require":{"any":[artists[1],artists[2]]}},{"require":duration},{"require":liked}]);
    assert!(
        loopback_edit(&original, prompt, possible.clone())
            .await
            .is_ok()
    );
    assert_eq!(
        loopback_edit(&draft, prompt, possible).await,
        Err(Error::Invalid)
    );
}

#[tokio::test]
async fn playlist_ai_distinguishes_retained_edits_from_affirmative_clauses() {
    let draft = SmartPlaylist {
        sort: Sort::MostPlayed,
        limit: Some(40),
        root: Group {
            mode: Mode::All,
            items: vec![Node::Condition(Condition::Liked { value: true })],
        },
        ..Default::default()
    };
    let name = json!({"name":"Night"});
    let random = json!({"sort":"random"});
    let unliked = json!({"require":{"liked":false}});
    for prompt in [
        "Name this playlist 'Night'. Do not change the sort to random. Keep my existing liked rule.",
        "Don't set the order to random; rename the playlist to 'Night' and preserve the liked filter.",
        "Keep the existing liked rule and rename the playlist to 'Night'. Do not add an unliked filter.",
        "Keep the original liked rule and name this playlist 'Night'. Don't use random sorting.",
    ] {
        assert!(
            loopback_edit(&draft, prompt, json!([name])).await.is_ok(),
            "{prompt}"
        );
        for extra in [&random, &unliked] {
            assert_eq!(
                loopback_edit(&draft, prompt, json!([name, extra])).await,
                Err(Error::Invalid),
                "{prompt}: {extra}"
            );
        }
    }
    let prompt =
        "Keep the existing liked filter, but sort randomly and name this playlist 'Night'.";
    assert!(
        loopback_edit(&draft, prompt, json!([name, random]))
            .await
            .is_ok()
    );
    assert_eq!(
        loopback_edit(&draft, prompt, json!([name])).await,
        Err(Error::Invalid)
    );
    let prompt = "Do not change the sort to random. Limit to 18 and require liked tracks.";
    assert!(
        loopback_edit(&draft, prompt, json!([{"limit":18}]))
            .await
            .is_ok()
    );
    assert_eq!(
        loopback_edit(&draft, prompt, json!([{"limit":18},unliked])).await,
        Err(Error::Invalid)
    );
}

#[tokio::test]
async fn playlist_ai_binds_duration_units_operators_and_existing_bounds() {
    let draft = SmartPlaylist::default();
    let limit = json!({"limit":100});
    for (bound, short, n) in [
        ("under 5 min", true, 300),
        ("shorter than 5m", true, 300),
        ("below 5 minutes", true, 300),
        ("over 90 secs", false, 90),
        ("longer than 1.25 hr", false, 4500),
        ("> 2h", false, 7200),
        ("at most 5 seconds", true, 6),
        ("no more than five min", true, 301),
        ("not under 3 mins", false, 179),
    ] {
        let prompt = format!("Limit to 100 and keep tracks {bound}.");
        let (right, reverse) = if short {
            ("shorter_than_seconds", "longer_than_seconds")
        } else {
            ("longer_than_seconds", "shorter_than_seconds")
        };
        let correct = json!([limit,{"require":{right:n}}]);
        assert!(
            loopback_edit(&draft, &prompt, correct).await.is_ok(),
            "{prompt}"
        );
        for wrong in [
            json!([limit]),
            json!([limit,{"require":{reverse:n}}]),
            json!([limit,{"require":{right:n-1}}]),
            json!([limit,{"require":{"any":[{right:n},{"liked":true}]}}]),
        ] {
            assert_eq!(
                loopback_edit(&draft, &prompt, wrong.clone()).await,
                Err(Error::Invalid),
                "{prompt}: {wrong}"
            );
        }
    }
    let prompt = "Limit to 100 and keep tracks under 5 min.";
    for ambiguous in [
        "under 5 meters",
        "under 5.00001 sec",
        "5 minutes or shorter",
    ] {
        assert!(unsupported_prompt(&format!(
            "Limit to 100 and keep tracks {ambiguous}."
        )));
    }
    for (op, seconds, allowed) in [
        (DurationOp::ShorterThan, 300, true),
        (DurationOp::ShorterThan, 240, true),
        (DurationOp::ShorterThan, 301, false),
        (DurationOp::LongerThan, 300, false),
    ] {
        let original = SmartPlaylist {
            root: Group {
                mode: Mode::All,
                items: vec![Node::Condition(Condition::Duration { op, seconds })],
            },
            ..Default::default()
        };
        assert_eq!(
            loopback_edit(&original, prompt, json!([limit]))
                .await
                .is_ok(),
            allowed
        );
    }
    let prompt = "Liked songs by A or B, but exclude tracks over 5 minutes.";
    let artists = json!({"require":{"any":[{"artist_is":"A"},{"artist_is":"B"}]}});
    let under = json!({"require":{"shorter_than_seconds":300}});
    let combined = "Songs by A or B and keep tracks under 5 minutes.";
    assert!(
        loopback_edit(&draft, combined, json!([artists, under]))
            .await
            .is_ok()
    );
    assert_eq!(
        loopback_edit(&draft, combined, json!([artists])).await,
        Err(Error::Invalid)
    );
    assert!(
        loopback_edit(
            &draft,
            prompt,
            json!([artists,{"require":{"liked":true}},{"require":{"shorter_than_seconds":300}}])
        )
        .await
        .is_ok()
    );
    assert_eq!(
        loopback_edit(
            &draft,
            prompt,
            json!([artists,{"require":{"liked":true}},{"require":{"longer_than_seconds":300}}])
        )
        .await,
        Err(Error::Invalid)
    );
    let prompt =
        "Liked tracks not played in the last 30 days, fewer than 3 skips, least played, limit 50.";
    let edits = json!([{"require":{"liked":true}},{"require":{"not_played_within_days":30}},{"require":{"skips_at_most":2}},{"sort":"least_played"},{"limit":50}]);
    assert!(loopback_edit(&draft, prompt, edits).await.is_ok());
}

#[tokio::test]
async fn playlist_ai_keeps_relative_filters_inside_a_prohibited_exclusion() {
    let draft = SmartPlaylist::default();
    let limit = json!({"limit":100});
    let never = json!({"require":{"never_played":true}});
    for join in ["but were", "and were", "but have", "but that were"] {
        let prompt = format!(
            "Limit to 100 and do not exclude tracks that are at least 5 minutes long {join} never played."
        );
        assert!(
            loopback_edit(&draft, &prompt, json!([limit])).await.is_ok(),
            "{join}"
        );
        assert_eq!(
            loopback_edit(&draft, &prompt, json!([limit, never])).await,
            Err(Error::Invalid),
            "{join}"
        );
    }
    let separate =
        "Do not exclude tracks over 5 minutes, but include never played tracks and limit to 100.";
    assert!(
        prompt_names("Do not exclude long tracks that are liked but do not have at least 2 plays.")
            .is_none()
    );
    assert!(
        loopback_edit(&draft, separate, json!([limit, never]))
            .await
            .is_ok()
    );
}

#[test]
fn playlist_ai_does_not_drop_an_unresolved_history_qualifier() {
    for prompt in [
        "Liked tracks with no recent play.",
        "Liked tracks with no recent plays.",
        "Liked tracks without a recent listen, sort by title.",
        "Liked tracks with no recent activity and limit to 100.",
        "Liked tracks with a recent play.",
        "Liked tracks with no recent skip.",
    ] {
        assert!(prompt_names(prompt).is_none(), "{prompt}");
    }
    assert!(prompt_names(r#"Liked tracks whose title contains "No Recent Play"."#).is_some());
}

#[tokio::test]
async fn playlist_ai_binds_a_separate_instruction_after_a_prohibition() {
    let prompt = "Limit to 100 and do not exclude tracks over 5 minutes, but have the playlist include only never played tracks.";
    let draft = SmartPlaylist::default();
    let limit = json!({"limit":100});
    assert_eq!(
        loopback_edit(&draft, prompt, json!([limit])).await,
        Err(Error::Invalid)
    );
    assert!(
        loopback_edit(
            &draft,
            prompt,
            json!([limit,{"require":{"never_played":true}}])
        )
        .await
        .is_ok()
    );
}

#[test]
fn playlist_ai_accounts_for_the_clause_before_binding_metadata() {
    for qualifier in [
        "with no listening history",
        "without listening history",
        "with no matching activity",
    ] {
        for field in [r#"whose title contains "Synthetic track""#, r#"by "Alice""#] {
            let prompt = format!("Liked tracks {qualifier} {field}.");
            assert!(prompt_names(&prompt).is_none(), "{prompt}");
        }
    }
    assert!(
        prompt_names(r#"Exclude tracks whose title contains "No listening history"."#).is_some()
    );
    assert!(
        prompt_names(r#"Liked tracks whose title does not contain "No listening history"."#)
            .is_some()
    );
}

#[test]
fn playlist_ai_checks_the_whole_requested_sort_direction() {
    for prompt in [
        "Change the sort to title Z-A.",
        "Change the sort to recently played, oldest first.",
        "Order by reverse alphabetical.",
        "Sort by title in reverse alphabetical order.",
        "Sort by duration ascending, longest first.",
    ] {
        assert!(prompt_names(prompt).is_none(), "{prompt}");
    }
    for (prompt, sort) in [
        ("Change the sort to title A-Z.", Sort::TitleAz),
        (
            "Sort by recently played, newest first.",
            Sort::RecentlyPlayed,
        ),
        (
            "Set the sort to duration descending and limit to 5.",
            Sort::DurationDesc,
        ),
    ] {
        assert_eq!(
            prompt_names(prompt).and_then(|p| p.sort),
            Some(sort),
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_accepts_explicit_recency_sort_assignments() {
    let draft = SmartPlaylist {
        sort: Sort::MostPlayed,
        limit: Some(40),
        ..Default::default()
    };
    let mut expected = draft.clone();
    expected.sort = Sort::RecentlyPlayed;
    for prompt in [
        "Change the sort to recently played.",
        "Set the sort order to recently played.",
        "Order by recently played.",
        "Sort these tracks by most recently played.",
    ] {
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"sort":"recently_played"}])).await,
            Ok(expected.clone()),
            "{prompt}"
        );
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"sort":"random"}])).await,
            Err(Error::Invalid)
        );
    }
    assert!(prompt_names("Liked tracks recently played.").is_none());
}

#[test]
fn playlist_ai_refuses_unbound_operands_in_an_otherwise_understood_edit() {
    for prompt in [
        "Sort by title, but set it to Z-A.",
        "Sort by title, but set it to Z-A, then limit to 3.",
        "Sort by title and use the opposite sequence.",
        r#"Liked tracks with zero listening activity whose title contains "Synthetic track"."#,
        r#"Tracks whose title contains "Synthetic track", with zero listening activity."#,
        "Liked tracks with sparse playback records, limited to 5.",
        r#"Add an OR group for three artists: "Alice" and "Energy"."#,
        "Create a playlist with an OR group. Limit to 100.",
        "Create a playlist with an OR group and limit to 100.",
        "Create a playlist with an AND group sorted by title.",
        r#"Create a playlist with an OR group and name the playlist "Energy"."#,
        r#"Create a playlist with an OR group for artist is "Alice" and liked tracks."#,
        r#"Create a playlist without an OR group for artists: "Alice" and "Energy"."#,
        r#"Sort by title and only include tracks with a duration and an OR group for artists: "Alice" and "Energy"."#,
    ] {
        assert!(prompt_names(prompt).is_none(), "{prompt}");
    }
    assert!(
        prompt_names(r#"Liked tracks whose title contains "Zero Listening Activity"."#).is_some()
    );
}

#[tokio::test]
async fn playlist_ai_keeps_the_requested_sort_and_separate_edits() {
    let draft = SmartPlaylist::default();
    for (prompt, edits) in [
        (
            "Sort by title, but set it to A-Z and limit to 3.",
            json!([{"sort":"title_az"},{"limit":3}]),
        ),
        (
            "Sort by duration, longest first.",
            json!([{"sort":"duration_desc"}]),
        ),
        (
            "Sort by title, and only include never played tracks.",
            json!([{"sort":"title_az"},{"require":{"never_played":true}}]),
        ),
        (
            "Limit to 100 and do not exclude tracks that are at least 5 minutes long and have not been played in the last 30 days.",
            json!([{"limit":100}]),
        ),
    ] {
        assert!(
            loopback_edit(&draft, prompt, edits).await.is_ok(),
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_dated_last_play_requires_a_recorded_play() {
    let draft = SmartPlaylist::default();
    let prompt = "Liked tracks last played more than 30 days ago.";
    let liked = json!({"require":{"liked":true}});
    let days = json!({"require":{"not_played_within_days":30}});
    assert_eq!(
        loopback_edit(&draft, prompt, json!([liked, days])).await,
        Err(Error::Invalid)
    );
    assert!(
        loopback_edit(
            &draft,
            prompt,
            json!([liked, days, {"require":{"plays_at_least":1}}])
        )
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn playlist_ai_duration_qualifier_requires_a_duration_predicate() {
    for prompt in [
        "Sort by title, and only tracks with a duration.",
        "Sort by title, and only include tracks with a duration.",
        "Include tracks with a duration and then limit to 10.",
        "Include tracks with a duration of at least 3 plays.",
        "Sort by title and only include tracks with a duration, then limit to 10.",
        "Sort by title and only include tracks with a playlist.",
        "Sort by title, and artist is.",
    ] {
        assert!(prompt_names(prompt).is_none(), "{prompt}");
    }
    assert!(prompt_names(r#"Liked tracks whose title contains "with a duration"."#).is_some());
    let draft = SmartPlaylist::default();
    for prompt in [
        "Sort by title, and only include tracks with a duration of at least 3 minutes.",
        "Sort by title and include tracks at least 3 minutes long.",
    ] {
        assert!(
            loopback_edit(
                &draft,
                prompt,
                json!([{"sort":"title_az"},{"require":{"longer_than_seconds":179}}])
            )
            .await
            .is_ok()
        );
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"sort":"title_az"}])).await,
            Err(Error::Invalid)
        );
    }
}

#[tokio::test]
async fn playlist_ai_excluding_old_recorded_plays_keeps_unplayed_tracks() {
    let draft = SmartPlaylist::default();
    let limit = json!({"limit":100});
    let recent = json!({"played_within_days":30});
    let never = json!({"never_played":true});
    let prompt = "Limit to 100 and exclude tracks last played more than 30 days ago.";
    assert_eq!(
        loopback_edit(&draft, prompt, json!([limit, {"require":recent}])).await,
        Err(Error::Invalid)
    );
    assert!(
        loopback_edit(
            &draft,
            prompt,
            json!([limit, {"require":{"any":[recent,never]}}])
        )
        .await
        .is_ok()
    );
    let omit_recent = "Limit to 100 and exclude tracks last played within the last 30 days.";
    assert!(
        loopback_edit(
            &draft,
            omit_recent,
            json!([limit, {"require":{"not_played_within_days":30}}])
        )
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn playlist_ai_keeps_a_prohibited_exclusion_out_of_the_patch() {
    let draft = SmartPlaylist::default();
    let limit = json!({"limit":100});
    let long = json!({"require":{"longer_than_seconds":299}});
    for phrase in ["do not exclude", "don't omit"] {
        let prompt = format!("Limit to 100 and {phrase} tracks at least 5 minutes long.");
        assert!(loopback_edit(&draft, &prompt, json!([limit])).await.is_ok());
        assert_eq!(
            loopback_edit(&draft, &prompt, json!([limit, long])).await,
            Err(Error::Invalid)
        );
    }
    let ambiguous = "Limit to 100 and do not exclude tracks under 3 minutes or over 5 minutes.";
    assert!(prompt_names(ambiguous).is_none());
    let explicit =
        "Do not exclude tracks under 3 minutes, but include liked tracks and limit to 100.";
    assert!(
        loopback_edit(&draft, explicit, json!([limit, {"require":{"liked":true}}]))
            .await
            .is_ok()
    );
    let prompt = "Limit to 100 and exclude tracks that are not at least 5 minutes long.";
    assert!(
        loopback_edit(&draft, prompt, json!([limit, long]))
            .await
            .is_ok()
    );
}

#[test]
fn playlist_ai_requires_a_window_for_a_last_play_filter() {
    for prompt in [
        "Liked tracks that haven't been played recently.",
        "Liked tracks I played a while ago.",
        "Liked tracks I haven't listened to lately, sort by title.",
        "Liked tracks with no plays in the last 30 days.",
        "Liked tracks I have not recently played.",
        "Liked tracks recently played.",
        "Liked tracks that I played.",
    ] {
        assert!(prompt_names(prompt).is_none(), "{prompt}");
    }
    assert!(prompt_names("Liked tracks, sort by recently played.").is_some());
    assert!(prompt_names(r#"Title contains "Recently Played"."#).is_some());
}

#[tokio::test]
async fn playlist_ai_requires_a_recorded_play_for_a_last_play_date() {
    let never = Condition::LastPlayed {
        op: LastPlayedOp::Never,
    };
    let zero = Condition::Plays {
        op: PlaysOp::Exactly,
        n: 0,
    };
    let one = Condition::Plays {
        op: PlaysOp::AtLeast,
        n: 1,
    };
    for (existing, prompt, reply, accepted) in [
        (
            never.clone(),
            "At least 1 play.",
            json!({"plays_at_least":1}),
            false,
        ),
        (
            zero.clone(),
            "Played within 30 days.",
            json!({"played_within_days":30}),
            false,
        ),
        (
            one.clone(),
            "Never played.",
            json!({"never_played":true}),
            false,
        ),
        (zero, "Never played.", json!({"never_played":true}), true),
        (
            one,
            "Played within 30 days.",
            json!({"played_within_days":30}),
            true,
        ),
        (
            never,
            "Not played within 30 days.",
            json!({"not_played_within_days":30}),
            true,
        ),
    ] {
        let draft = SmartPlaylist {
            root: Group {
                mode: Mode::All,
                items: vec![Node::Condition(existing)],
            },
            ..Default::default()
        };
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"require":reply}]))
                .await
                .is_ok(),
            accepted,
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_exclusion_applies_to_the_whole_relative_clause() {
    let draft = SmartPlaylist::default();
    assert!(prompt_names("Liked tracks not played in the last several days.").is_none());
    assert!(
        prompt_names("Liked tracks that haven't recently been played in the last 30 days.")
            .is_none()
    );
    for (prompt, wanted, wrong) in [
        (
            "Exclude tracks that I haven't played in the past 30 days.",
            json!({"played_within_days":30}),
            json!({"not_played_within_days":30}),
        ),
        (
            "Tracks never played within 30 days.",
            json!({"not_played_within_days":30}),
            json!({"never_played":true}),
        ),
        (
            "Exclude tracks that are at least 5 minutes long.",
            json!({"shorter_than_seconds":300}),
            json!({"longer_than_seconds":299}),
        ),
        (
            "Exclude tracks at least 5 minutes long.",
            json!({"shorter_than_seconds":300}),
            json!({"shorter_than_seconds":301}),
        ),
        (
            "Exclude tracks that are at most 5 minutes long.",
            json!({"longer_than_seconds":300}),
            json!({"longer_than_seconds":299}),
        ),
        (
            "Tracks that have not been played in the last 30 days.",
            json!({"not_played_within_days":30}),
            json!({"played_within_days":30}),
        ),
        (
            "Tracks that haven't been played in the last 30 days.",
            json!({"not_played_within_days":30}),
            json!({"played_within_days":30}),
        ),
        (
            "Exclude tracks that have not been played in the last 30 days.",
            json!({"played_within_days":30}),
            json!({"not_played_within_days":30}),
        ),
    ] {
        for (condition, accepted) in [(wanted, true), (wrong, false)] {
            assert_eq!(
                loopback_edit(&draft, prompt, json!([{"require":condition}]))
                    .await
                    .is_ok(),
                accepted,
                "{prompt}"
            );
        }
    }
}

#[tokio::test]
async fn playlist_ai_checks_history_windows_and_counts_on_the_same_track() {
    for (op, accepted) in [
        (LastPlayedOp::NotWithinDays(7), true),
        (LastPlayedOp::NotWithinDays(30), false),
        (LastPlayedOp::NotWithinDays(60), false),
        (LastPlayedOp::Never, false),
    ] {
        let draft = SmartPlaylist {
            root: Group {
                mode: Mode::All,
                items: vec![Node::Condition(Condition::LastPlayed { op })],
            },
            ..Default::default()
        };
        assert_eq!(
            loopback_edit(
                &draft,
                "Include tracks played in the last 30 days.",
                json!([{"require":{"played_within_days":30}}])
            )
            .await
            .is_ok(),
            accepted,
            "{op:?}"
        );
    }
    for (existing, prompt, reply, accepted) in [
        (
            Condition::Plays {
                op: PlaysOp::AtMost,
                n: 3,
            },
            "At least 3 plays.",
            json!({"plays_at_least":3}),
            true,
        ),
        (
            Condition::Plays {
                op: PlaysOp::Exactly,
                n: 2,
            },
            "At least 3 plays.",
            json!({"plays_at_least":3}),
            false,
        ),
        (
            Condition::Skips {
                op: SkipsOp::AtLeast,
                n: 3,
            },
            "Fewer than 3 skips.",
            json!({"skips_at_most":2}),
            false,
        ),
    ] {
        let draft = SmartPlaylist {
            root: Group {
                mode: Mode::All,
                items: vec![Node::Condition(existing)],
            },
            ..Default::default()
        };
        assert_eq!(
            loopback_edit(&draft, prompt, json!([{"require":reply}]))
                .await
                .is_ok(),
            accepted,
            "{prompt}"
        );
    }
}

#[tokio::test]
async fn playlist_ai_refines_the_effective_selection_and_checks_the_final_name() {
    let energy = json!({"artist_is":"Energy"});
    let alice = json!({"artist_is":"Alice"});
    let edits = json!([{"name":"High Energy"},{"require":{"any":[energy,alice]}},{"limit":25}]);
    let original = loopback_edit(
        &SmartPlaylist::default(),
        r#"Name this playlist "High Energy", add songs by either Energy or Alice and limit to 25."#,
        edits,
    )
    .await
    .unwrap();
    let prompt = r#"Require artist to be exactly "Energy" and limit to 25."#;
    let change_limit = json!([{"limit":25}]);
    assert_eq!(
        loopback_edit(&original, prompt, change_limit.clone()).await,
        Err(Error::Invalid)
    );
    assert_eq!(
        loopback_edit(&original, prompt, json!([{"require":energy},{"limit":26}])).await,
        Err(Error::Invalid)
    );
    let refined = loopback_edit(&original, prompt, json!([{"require":energy}]))
        .await
        .unwrap();
    assert!(refined.root.items.starts_with(&original.root.items));
    assert_eq!(
        loopback_edit(&refined, prompt, change_limit.clone()).await,
        Ok(refined.clone())
    );
    let either = "Songs by either Alice or Energy.";
    let repeat = json!([{"require":energy}]);
    assert_eq!(
        loopback_edit(&original, either, repeat.clone()).await,
        Err(Error::Invalid)
    );
    assert!(loopback_edit(&refined, either, repeat).await.is_ok());
    // Each branch independently implies Energy, even without a top-level Energy condition.
    let branches = json!({"any":[energy,{"all":[{"liked":true},energy]}]});
    let edits = json!([{"require":branches},{"limit":25}]);
    let implied = loopback_edit(
        &SmartPlaylist::default(),
        "Include songs by Energy and limit to 25.",
        edits,
    )
    .await
    .unwrap();
    assert_eq!(
        loopback_edit(&implied, prompt, change_limit.clone()).await,
        Ok(implied)
    );
    let rename = "Set the playlist name to 'High Energy'.";
    assert_eq!(
        loopback_edit(&original, rename, change_limit).await,
        Ok(original.clone())
    );
    assert_eq!(
        loopback_edit(&original, rename, json!([{"name":"Quiet"}])).await,
        Err(Error::Invalid)
    );
    let blank = SmartPlaylist::default();
    assert_eq!(
        loopback_edit(&blank, rename, json!([{"require":{"in_playlist":"p1"}}])).await,
        Err(Error::Invalid)
    );
    for prompt in [
        rename,
        "Change the name of this playlist to High Energy.",
        "Call this playlist High Energy.",
    ] {
        assert_eq!(
            loopback_edit(&blank, prompt, json!([{"name":"High Energy"}]))
                .await
                .unwrap()
                .name,
            "High Energy"
        );
    }
    let rename_existing = r#"Rename the playlist named "High Energy" to "Quiet"."#;
    assert_eq!(
        loopback_edit(&original, rename_existing, json!([{"name":"Wrong"}])).await,
        Err(Error::Invalid)
    );
    assert_eq!(
        loopback_edit(&original, rename_existing, json!([{"name":"Quiet"}]))
            .await
            .unwrap()
            .name,
        "Quiet"
    );
}

#[test]
fn playlist_ai_context_excludes_ambiguous_names_credentials_and_opaque_references() {
    let playlists: Vec<_> = [
        ("PL1", "Good name"),
        ("PL2", "Duplicate"),
        ("PL3", " duplicate "),
        ("PL4", "C:\\private"),
        ("PL5", "PL1"),
        ("PL6", "https://stream"),
        ("PL7", "My fake-key"),
        ("PL8", "p1100000001"),
        ("PL9", "First"),
        ("PL9", "Second"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    let aliases = Aliases::new(&playlists, true, "fake-key");
    assert_eq!(aliases.0, [("PL1".into(), "Good name".into())]);
    let values = [
        "Keep artist",
        "x@y.invalid",
        "0123456789abcdef",
        "SAPISID",
        "C:\\profile",
        "Bearer fake-key",
        "p1100000001!",
        "https://stream/track",
        "PL8",
    ];
    let draft = SmartPlaylist {
        root: Group {
            mode: Mode::Any,
            items: values
                .iter()
                .map(|s| {
                    Node::Condition(Condition::Artist {
                        op: ArtistOp::Is,
                        text: s.to_string(),
                    })
                })
                .collect(),
        },
        ..Default::default()
    };
    let context = serde_json::to_value(
        aliases
            .context(&draft, &playlists, true, "fake-key")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        context["existing_rules"]["group"]["items"][0]["value"],
        "Keep artist"
    );
    assert!(
        context["existing_rules"]["group"]["items"]
            .as_array()
            .unwrap()[1..]
            .iter()
            .all(|node| node["value"].is_null())
    );
    let private = Aliases::new(&playlists, false, "");
    assert!(
        private
            .context(&draft, &playlists, false, "")
            .unwrap()
            .is_none()
    );
    assert!(private.id("p1").is_err());
    let names: Vec<_> = (0..40)
        .map(|i| (format!("PL{i}"), format!("Music {i}")))
        .collect();
    assert_eq!(Aliases::new(&names, true, "").0.len(), 32);
}
