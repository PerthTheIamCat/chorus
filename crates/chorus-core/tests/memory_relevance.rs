use chorus_core::{memory, store::Store};

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    let c = s.conn();
    for t in [
        "deploys go through GitHub Actions on tag push",
        "database is PostgreSQL 16 with pgbouncer",
        "ผู้ใช้ชอบให้ตอบเป็นภาษาไทย",
        "tests live under tests/ and use pytest",
        "never commit .env files",
        "frontend uses SvelteKit with Tailwind",
    ] {
        memory::add(c, 1, t).unwrap();
    }
    s
}

#[test]
fn the_fact_about_the_question_comes_first() {
    let s = store();
    let got = memory::relevant(s.conn(), 1, "how do we deploy a release with actions?", 3).unwrap();
    assert!(got[0].text.contains("GitHub Actions"), "{:?}", got.iter().map(|f| &f.text).collect::<Vec<_>>());
    let got = memory::relevant(s.conn(), 1, "ตอบเป็นภาษาไทยให้หน่อย", 2).unwrap();
    assert!(got[0].text.contains("ภาษาไทย"));
}

#[test]
fn pinned_facts_survive_an_unrelated_query() {
    let s = store();
    let id = memory::top(s.conn(), 1, 10).unwrap().into_iter().find(|f| f.text.contains(".env")).unwrap().id;
    s.conn().execute("UPDATE fact SET pinned = 1 WHERE id = ?1", [id]).unwrap();
    let got = memory::relevant(s.conn(), 1, "postgres connection pool", 2).unwrap();
    assert!(got.iter().any(|f| f.text.contains(".env")));
    assert!(got.iter().any(|f| f.text.contains("PostgreSQL")));
}

#[test]
fn empty_query_and_small_k_behave_like_top() {
    let s = store();
    assert_eq!(memory::relevant(s.conn(), 1, "  ", 4).unwrap().len(), 4);
    assert_eq!(memory::relevant(s.conn(), 1, "deploy", 0).unwrap().len(), 0);
    // A large k returns the matches, not the whole store (R2).
    let got = memory::relevant(s.conn(), 1, "deploy", 100).unwrap();
    assert!(got.len() < 6 && got[0].text.contains("GitHub Actions"));
}

#[test]
fn unrelated_facts_are_left_out_even_when_there_is_room() {
    let s = store();
    // Room for 6, but only the deploy fact is about the question.
    let got = memory::relevant(s.conn(), 1, "how do we deploy a release with actions?", 6).unwrap();
    assert!(got[0].text.contains("GitHub Actions"));
    assert!(got.len() < 6, "topped up with unrelated facts: {:?}", got.iter().map(|f| &f.text).collect::<Vec<_>>());
    assert!(!got.iter().any(|f| f.text.contains("SvelteKit")));
}

#[test]
fn a_rare_word_in_the_question_finds_its_fact_among_many() {
    let s = store();
    for i in 0..40 {
        memory::add(s.conn(), 1, &format!("note {i}: the build runs on the shared runner pool")).unwrap();
    }
    memory::add(s.conn(), 1, "staging uses pgbouncer in transaction mode").unwrap();
    let got = memory::relevant(s.conn(), 1, "what pool mode does pgbouncer run in?", 3).unwrap();
    assert!(got.iter().any(|f| f.text.contains("pgbouncer")), "{:?}", got.iter().map(|f| &f.text).collect::<Vec<_>>());
    assert!(got[0].text.contains("pgbouncer") || got[0].text.contains("PostgreSQL"));
}

#[test]
fn thai_still_matches_in_the_middle_of_a_sentence() {
    let s = store();
    let got = memory::relevant(s.conn(), 1, "อยากให้ตอบภาษาไทย", 2).unwrap();
    assert!(got.first().is_some_and(|f| f.text.contains("ภาษาไทย")), "{:?}", got.iter().map(|f| &f.text).collect::<Vec<_>>());
}

#[test]
fn the_old_ngram_ranking_is_one_switch_away() {
    let s = store();
    std::env::set_var("CHORUS_MEMORY_LEXICAL", "ngram");
    let got = memory::relevant(s.conn(), 1, "how do we deploy a release with actions?", 3).unwrap();
    std::env::remove_var("CHORUS_MEMORY_LEXICAL");
    assert!(got[0].text.contains("GitHub Actions"));
}
