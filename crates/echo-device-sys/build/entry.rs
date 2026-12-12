use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

/// The screen module with one build-only change: the device role names the
/// folder of the screen UI it extracted from its own binary, instead of the
/// folder next to the executable that the fork's bundles used.
pub fn screen(vendor: &Path, out: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let mut source = fs::read_to_string(vendor.join("src/hassmic/screen.c"))?;
    let upstream = "static const char *next_to_me(const char *file, char *buf, size_t n)
{
";
    if source.matches(upstream).count() != 1 {
        return Err("hassmic screen no longer contains exactly one `next_to_me`".into());
    }
    source = source.replacen(upstream, SCREEN_DIR, 1);
    let screen = out.join("hassmic_screen.c");
    fs::write(&screen, source)?;
    Ok(screen)
}

const SCREEN_DIR: &str = r#"static const char *echo_screen_dir;
void echo_hassmic_screen_dir(const char *dir) { echo_screen_dir = dir; }

static const char *next_to_me(const char *file, char *buf, size_t n)
{
    if (echo_screen_dir) { snprintf(buf, n, "%s/%s", echo_screen_dir, file); return buf; }
"#;

/// The Android audio backend with one build-only change: a call may set its
/// own ASP volume index over `state/capture`'s and put that one back
/// (`echo_hassmic_asp_index`). The periodic send then keeps the call's, and
/// the index is read under the send's lock.
pub fn audio(vendor: &Path, out: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let mut source = fs::read_to_string(vendor.join("src/hassmic/audio_android.c"))?;
    if source.matches(ASP_SEND).count() != 1 {
        return Err("hassmic audio_android no longer contains exactly one `asp_send`".into());
    }
    source = source.replacen(ASP_SEND, ASP_INDEX, 1);
    let audio = out.join("hassmic_audio_android.c");
    fs::write(&audio, source)?;
    Ok(audio)
}

const ASP_SEND: &str = r#"static void asp_send(void)
{
    struct afe_call c; char line[120];
    if (cap_conf.source != CAPSRC_VOICE_COMMUNICATION || capsrc_asp_argv(&c, cap_conf.asp_index)) return;
    pthread_mutex_lock(&asp_lock);
    int st = capsrc_run(c.argv, ASP_SEND_TIMEOUT_MS);
    if (capsrc_asp_say(&asp_last, st)) { capsrc_asp_line(line, sizeof line, cap_conf.asp_index, st); fprintf(stderr, "%s\n", line); }
    pthread_mutex_unlock(&asp_lock);
}
"#;

const ASP_INDEX: &str = r#"static int asp_own = -1;                    /* under asp_lock: state/capture's index once a call set its own */
static void asp_send(void)
{
    struct afe_call c; char line[120];
    if (cap_conf.source != CAPSRC_VOICE_COMMUNICATION) return;
    pthread_mutex_lock(&asp_lock);
    int index = cap_conf.asp_index;
    if (!capsrc_asp_argv(&c, index)) {
        int st = capsrc_run(c.argv, ASP_SEND_TIMEOUT_MS);
        if (capsrc_asp_say(&asp_last, st)) { capsrc_asp_line(line, sizeof line, index, st); fprintf(stderr, "%s\n", line); }
    }
    pthread_mutex_unlock(&asp_lock);
}

static void *asp_send_once(void *arg) { (void)arg; asp_send(); return NULL; }

/* A call's own index (1..100), or 0 for state/capture's again: sent at once on a thread of its own (the service tool
 * takes ~0.1 s; the caller holds the core lock), then every ASP_SEND_EVERY_S as before.  0 with VOICE_RECOGNITION,
 * which has no such index. */
int echo_hassmic_asp_index(int index)
{
    pthread_t t;
    if (index < 0 || index > ASP_INDEX_MAX) return 0;
    pthread_once(&cap_conf_once, cap_conf_init);
    if (cap_conf.source != CAPSRC_VOICE_COMMUNICATION) return 0;
    pthread_mutex_lock(&asp_lock);
    if (asp_own < 0) asp_own = cap_conf.asp_index;
    cap_conf.asp_index = index ? index : asp_own;
    fprintf(stderr, "asp: volume index %d for %s\n", cap_conf.asp_index, index ? "a call" : "the device");
    pthread_mutex_unlock(&asp_lock);
    if (!pthread_create(&t, NULL, asp_send_once, NULL)) pthread_detach(t);
    return 1;
}
"#;

// Keep the pinned source available for comparisons. These build-only changes
// stop the shared dispatcher from selecting excluded optional services.
pub fn source(vendor: &Path, out: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let mut source = fs::read_to_string(vendor.join("src/hassmic/main.c"))?;
    for (upstream, satellite) in [
        ("static const struct proto *proto = &proto_esphome;", REGISTRATION),
        (
            "core_duplex && proto != &proto_wyoming",
            "core_duplex && proto != &echo_hassmic_wyoming",
        ),
        (
            "case 'P': proto = !strcmp(optarg, \"wyoming\") ? &proto_wyoming : &proto_esphome; break;",
            "case 'P': if (strcmp(optarg, \"wyoming\")) { fputs(\"hassmic: only Wyoming is available\\n\", stderr); return 2; } break;",
        ),
        (
            "case 'T': { char tok[160]; sendspin_init(); sendspin_pairing_token(tok, sizeof tok); puts(tok); return 0; }",
            "case 'T': fputs(\"hassmic: Sendspin is unavailable\\n\", stderr); return 2;",
        ),
        ("static int ota_port = 28929;", "static int ota_port = 0;"),
        ("int core_web_port = 28931;", "int core_web_port = 0;"),
        ("core_sendspin_port = 28928;", "core_sendspin_port = 0;"),
        (
            "    signal(SIGPIPE, SIG_IGN);",
            "    int unix_listener = echo_hassmic_prepare_listener();\n    if (unix_listener == -1) return 1;\n    signal(SIGPIPE, SIG_IGN);",
        ),
        (
            "    int ls = net_listen(core_port);",
            "#ifdef __ANDROID__\n    int ls = unix_listener;\n#else\n    int ls = unix_listener >= 0 ? unix_listener : net_listen(core_port);\n#endif",
        ),
        (
            "    fprintf(stderr, \"hassmic \" VERSION \" (\" BUILD \") %s on %d, wake=%s\\n\", proto->id, core_port, core_local_wake ? \"local\" : \"remote\");",
            "    if (unix_listener >= 0) echo_hassmic_unix_ready();\n    else fprintf(stderr, \"hassmic \" VERSION \" (\" BUILD \") %s on %d, wake=%s\\n\", proto->id, core_port, core_local_wake ? \"local\" : \"remote\");",
        ),
        (
            "        int c = net_accept(ls);",
            "#ifdef __ANDROID__\n        int c = echo_hassmic_accept_unix(ls);\n#else\n        int c = unix_listener >= 0 ? echo_hassmic_accept_unix(ls) : net_accept(ls);\n#endif",
        ),
        (
            "          setsockopt(c, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof tv); setsockopt(c, SOL_SOCKET, SO_KEEPALIVE, &on, sizeof on);",
            "          setsockopt(c, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof tv);\n          if (unix_listener < 0) { setsockopt(c, SOL_SOCKET, SO_KEEPALIVE, &on, sizeof on);",
        ),
        (
            "setsockopt(c, IPPROTO_TCP, TCP_USER_TIMEOUT, &user_ms, sizeof user_ms); }",
            "setsockopt(c, IPPROTO_TCP, TCP_USER_TIMEOUT, &user_ms, sizeof user_ms); } }",
        ),
    ] {
        if source.matches(upstream).count() != 1 {
            return Err(format!("hassmic main no longer contains exactly one `{upstream}`").into());
        }
        source = source.replacen(upstream, satellite, 1);
    }
    source.push_str(CORE_ACCESS);
    let main = out.join("hassmic_main.c");
    fs::write(&main, source)?;
    Ok(main)
}

const REGISTRATION: &str = r#"
extern int echo_hassmic_prepare_listener(void);
extern void echo_hassmic_unix_ready(void);
extern int echo_hassmic_accept_unix(int fd);

static struct proto echo_hassmic_wyoming = {
    .id = "wyoming", .port = 16700, .threaded = 0,
};
static const struct proto *proto = &echo_hassmic_wyoming;

void echo_hassmic_register(
    void (*serve)(int), void (*start)(void), void (*audio)(const void *, size_t),
    void (*played)(void), void (*volume_changed)(int), void (*mute_changed)(int),
    void (*print_mdns)(void))
{
    echo_hassmic_wyoming.serve = serve;
    echo_hassmic_wyoming.start = start;
    echo_hassmic_wyoming.audio = audio;
    echo_hassmic_wyoming.played = played;
    echo_hassmic_wyoming.volume_changed = volume_changed;
    echo_hassmic_wyoming.mute_changed = mute_changed;
    echo_hassmic_wyoming.print_mdns = print_mdns;
}
"#;

// Expose platform types and constants through the native headers.
const CORE_ACCESS: &str = r#"
void echo_hassmic_lock(void) { pthread_mutex_lock(&core_lock); }
void echo_hassmic_unlock(void) { pthread_mutex_unlock(&core_lock); }
int echo_hassmic_listening(void) { return core_state() == LISTENING; }
void echo_hassmic_detection(void) { core_set_state(LISTENING); }
void echo_hassmic_thinking(void) { core_set_state(THINKING); }
void echo_hassmic_heard(const char *text) { screen_words(SCREEN_WORDS_HEARD, text); }
const char *echo_hassmic_model(void) { return board.model; }
long long echo_hassmic_millis(void) { return mono_ms(); }
const char *echo_hassmic_wake_word(void)
{
    const struct core_wake_word *list;
    int count = core_wake_words(&list), index = core_wake_word(-1);
    return index >= 0 && index < count ? list[index].id : "alexa";
}
void echo_hassmic_shutdown(int fd) { shutdown(fd, SHUT_RDWR); }
/* -D: the client's own run (hassmic-start-run), listening at once with no wake word, as a follow-up question's.
 * Not while muted, unlinked or not running, or while a run is already open.  1: started */
int echo_hassmic_start_run(void)
{
    if (!core_duplex || !connected || !satellite_running || core_muted() || atomic_load(&streaming) || state != IDLE)
        return 0;
    follow_up = 1;
    pipeline_start(0);
    follow_up = 0;
    return 1;
}
"#;
