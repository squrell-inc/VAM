use super::*;

const GOOD: &str = "# syntax=vamfile-lite/1
FROM vam/python:1
RUNTIME java@21
PACKAGES apt postgresql-client poppler-utils=24.08.0-3
PACKAGES pip pdfplumber==0.11.4
PACKAGES npm @mermaid-js/mermaid-cli@11.4.0
COPY files/acme-root.pem /usr/local/share/ca-certificates/acme-root.pem
ENV PGCONNECT_TIMEOUT=10
LABEL org.opencontainers.image.source=https://github.com/acme/agent-images
VM min-vcpu=1 min-memory=1024
TEST pdftotext -v && psql --version && java -version
";

fn errs(text: &str) -> Vec<String> {
    parse(text)
        .expect_err("recipe should be refused")
        .into_iter()
        .map(|e| e.to_string())
        .collect()
}

fn one(body: &str) -> String {
    format!("# syntax=vamfile-lite/1\nFROM vam/base:2\n{body}\nTEST true\n")
}

#[test]
fn the_design_example_parses() {
    let r = parse(GOOD).expect("good recipe");
    assert_eq!(r.from.to_string(), "vam/python:1");
    assert_eq!(
        r.runtimes,
        vec![Runtime {
            name: "java".into(),
            major: 21
        }]
    );
    assert_eq!(r.packages.len(), 4);
    assert_eq!(r.packages[1].version.as_deref(), Some("24.08.0-3"));
    assert_eq!(r.packages[3].name, "@mermaid-js/mermaid-cli");
    assert_eq!(
        r.vm,
        VmFloor {
            min_vcpu: Some(1),
            min_memory_mib: Some(1024)
        }
    );
    assert_eq!(r.tests.len(), 1);
    assert_eq!(managers(&r).len(), 3);
}

#[test]
fn the_syntax_line_is_required_and_exact() {
    assert!(errs("FROM vam/base:2\nTEST true\n")[0].contains("first line must be"));
    assert!(
        errs("# syntax=vamfile-lite/2\nFROM vam/base:2\nTEST true\n")[0].contains("not supported")
    );
}

#[test]
fn run_and_the_other_full_vamfile_directives_are_refused_naming_the_directive() {
    for d in [
        "RUN",
        "ARG",
        "SECRET",
        "BUILD_EGRESS",
        "USER",
        "WORKDIR",
        "ENTRYPOINT",
        "CMD",
        "EXPOSE",
        "VOLUME",
        "HEALTHCHECK",
        "ONBUILD",
        "WARM",
    ] {
        let e = errs(&one(&format!("{d} x")));
        assert!(
            e.iter()
                .any(|m| m.contains(&format!("`{d}` is not allowed"))),
            "{d}: {e:?}"
        );
    }
}

#[test]
fn from_comes_first_once_and_names_an_image() {
    assert!(
        errs("# syntax=vamfile-lite/1\nPACKAGES apt jq\nFROM vam/base:2\nTEST true\n")
            .iter()
            .any(|m| m.contains("first directive must be FROM"))
    );
    assert!(
        errs("# syntax=vamfile-lite/1\nFROM vam/base:2\nFROM vam/node:1\nTEST true\n")
            .iter()
            .any(|m| m.contains("appears once"))
    );
    assert!(
        errs("# syntax=vamfile-lite/1\nFROM debian:trixie\nTEST true\n")[0]
            .contains("namespace/name:major")
    );
    assert!(errs("# syntax=vamfile-lite/1\nTEST true\n")
        .iter()
        .any(|m| m.contains("exactly one FROM")));
}

#[test]
fn check_from_allows_vam_images_and_released_ones_only() {
    let r = parse("# syntax=vamfile-lite/1\nFROM acme/base:1\nTEST true\n").expect("parses");
    assert!(r.check_from(|_| false).is_err());
    assert!(r.check_from(|i| i.to_string() == "acme/base:1").is_ok());
    let v = parse(&one("")).expect("parses");
    assert!(v.check_from(|_| false).is_ok());
}

#[test]
fn a_recipe_needs_a_test() {
    assert!(errs("# syntax=vamfile-lite/1\nFROM vam/base:2\n")
        .iter()
        .any(|m| m.contains("at least one TEST")));
}

#[test]
fn runtimes_come_from_the_maintained_set() {
    assert!(parse(&one("RUNTIME node@24")).is_ok());
    assert!(errs(&one("RUNTIME ruby@3"))[0].contains("maintained set"));
    assert!(errs(&one("RUNTIME java"))[0].contains("name@major"));
    assert!(errs(&one("RUNTIME java@21\nRUNTIME java@17"))[0].contains("twice"));
}

#[test]
fn packages_must_be_exact() {
    assert!(errs(&one("PACKAGES pip requests"))[0].contains("exact version with =="));
    assert!(errs(&one("PACKAGES pip requests>=2"))[0].contains("exact version with =="));
    assert!(errs(&one("PACKAGES pip requests==2.*"))[0].contains("not an exact version"));
    assert!(errs(&one("PACKAGES npm left-pad"))[0].contains("exact version"));
    assert!(errs(&one("PACKAGES npm left-pad@^1.3.0"))[0].contains("no ranges"));
    assert!(errs(&one("PACKAGES apt Jq"))[0].contains("Debian names"));
    assert!(errs(&one("PACKAGES gem rails"))[0].contains("apt, pip or npm"));
    assert!(errs(&one("PACKAGES apt jq\nPACKAGES apt jq"))[0].contains("listed twice"));
    assert!(parse(&one("PACKAGES npm left-pad@1.3.0 @scope/x@2.0.0-rc.1")).is_ok());
}

#[test]
fn copy_stays_inside_the_recipe_and_off_the_nodes_paths() {
    assert!(parse(&one("COPY files/a.txt /opt/a.txt")).is_ok());
    for src in ["/etc/passwd", "../x", "files/../../x", "files/*.pem"] {
        assert!(
            errs(&one(&format!("COPY {src} /opt/x")))[0].contains("relative file"),
            "{src}"
        );
    }
    for dest in [
        "/sbin/init",
        "/etc/vam/x",
        "/usr/lib/vam/y",
        "/mnt/drive9/z",
        "/tmp",
        "/work/a",
        "/opt/../etc/x",
        "opt/x",
    ] {
        let e = errs(&one(&format!("COPY files/a {dest}")));
        assert!(e[0].contains("COPY destination"), "{dest}: {e:?}");
    }
}

#[test]
fn env_and_label_are_literal_and_carry_no_secret() {
    assert!(errs(&one("ENV HOME=$X"))[0].contains("no expansion"));
    assert!(errs(&one("ENV AWS=AKIAABCDEFGHIJKLMNOP"))[0].contains("secret"));
    assert!(
        errs(&one("LABEL token=ghp_abcdefghijklmnopqrstuvwxyz0123456789"))[0].contains("secret")
    );
    assert!(errs(&one("ENV LD_PRELOAD=/x.so"))[0].contains("reserved"));
    assert!(errs(&one("ENV VAM_X=1"))[0].contains("reserved"));
    assert!(errs(&one("ENV lower=1"))[0].contains("not valid"));
    assert!(errs(&one("ENV A=1\nENV A=2"))[0].contains("set twice"));
}

#[test]
fn vm_is_a_floor_inside_bounds() {
    assert_eq!(
        parse(&one("VM min-memory=2048"))
            .expect("ok")
            .vm
            .min_memory_mib,
        Some(2048)
    );
    assert!(errs(&one("VM min-vcpu=0"))[0].contains("1 to 8"));
    assert!(errs(&one("VM min-memory=64"))[0].contains("128 to 16384"));
    assert!(errs(&one("VM cpus=2"))[0].contains("not min-vcpu"));
    assert!(errs(&one("VM"))[0].contains("needs"));
    assert!(errs(&one("VM min-vcpu=1\nVM min-vcpu=2"))[0].contains("once"));
}

#[test]
fn continuations_and_comments_work_and_errors_name_their_line() {
    let r = parse("# syntax=vamfile-lite/1\n\n# a comment\nFROM vam/base:2\nPACKAGES apt \\\n  jq \\\n  curl\nTEST true\n").expect("parses");
    assert_eq!(r.packages.len(), 2);
    let e = parse("# syntax=vamfile-lite/1\nFROM vam/base:2\nRUN x\nTEST true\n")
        .expect_err("run")
        .remove(0);
    assert_eq!(e.line, 3);
    assert!(
        parse("# syntax=vamfile-lite/1\nfrom vam/base:2\nTEST true\n").is_err(),
        "directives are uppercase"
    );
}

#[test]
fn every_problem_is_reported() {
    let e = errs("# syntax=vamfile-lite/1\nFROM vam/base:2\nRUN a\nPACKAGES pip x\nTEST true\n");
    assert_eq!(e.len(), 2, "{e:?}");
}
