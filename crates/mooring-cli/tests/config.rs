//! 配置解析：JSON 本身，以及把它读成目标。
//!
//! 这份文件由人手改，所以两条判据：**写错要能指到位置**，**写歪不能被静默忽略**。
//! 前者靠字节偏移，后者靠「认不出的字段直接报错」——`mount_point` 少一个字母如果被放过，
//! 程序会拿空挂载点去跑，而人以为自己写对了。

use mooring_cli::json::{self, Value};
use mooring_cli::{SyncBackend, SyncMode, SyncTrigger, TargetConfig, WindowControls, parse};
use mooring_core::{Intent, Interval};

fn parse_json(text: &str) -> Value {
    json::parse(text).expect("应当解析成功")
}

// ── JSON ──────────────────────────────────────────────────────────────

#[test]
fn reads_the_six_kinds_of_value() {
    let value = parse_json(r#"{"a":null,"b":true,"c":false,"d":1.5,"e":"text","f":[1,2]}"#);
    assert_eq!(value.get("a"), Some(&Value::Null));
    assert_eq!(value.get("b"), Some(&Value::Bool(true)));
    assert_eq!(value.get("c"), Some(&Value::Bool(false)));
    assert_eq!(value.get("d").and_then(Value::as_num), Some(1.5));
    assert_eq!(value.get("e").and_then(Value::as_str), Some("text"));
    assert_eq!(value.get("f").and_then(Value::as_arr).map(<[_]>::len), Some(2));
}

#[test]
fn nested_objects_and_empty_collections() {
    let value = parse_json(r#"{"a":{"b":[{"c":{}},[]]}}"#);
    let inner = value
        .get("a")
        .and_then(|v| v.get("b"))
        .and_then(Value::as_arr)
        .expect("应当有数组");
    assert_eq!(inner.len(), 2);
    assert_eq!(inner[0].get("c"), Some(&Value::Obj(Vec::new())));
}

#[test]
fn strings_carry_escapes_and_chinese() {
    let value = parse_json(r#"{"s":"行\n制表\t引号\"反斜杠\\斜杠\/\u4e2d"}"#);
    assert_eq!(
        value.get("s").and_then(Value::as_str),
        Some("行\n制表\t引号\"反斜杠\\斜杠/中")
    );
}

#[test]
fn numbers_accept_signs_and_exponents() {
    for text in ["-1", "0", "12", "-0.5", "1e3", "2.5E-2"] {
        assert!(
            json::parse(text).expect("应当解析成功").as_num().is_some(),
            "{text} 应当读成数字"
        );
    }
}

#[test]
fn whitespace_anywhere_between_tokens_is_fine() {
    let value = parse_json("{\n\t\"a\" : [ 1 , 2 ]\r\n}");
    assert_eq!(value.get("a").and_then(Value::as_arr).map(<[_]>::len), Some(2));
}

#[test]
fn garbage_after_the_value_is_rejected() {
    // 静默忽略尾部等于把「文件被拼过两遍」当成正常，第二份配置永远不生效。
    let err = json::parse("{\"a\":1} {\"b\":2}").expect_err("应当报错");
    assert!(err.what.contains("多余"), "{}", err.what);
}

#[test]
fn an_unterminated_string_is_rejected() {
    assert!(json::parse("{\"a\":\"没有收尾}").is_err());
}

#[test]
fn a_raw_control_character_in_a_string_is_rejected() {
    // 裸 TAB 会让后面所有偏移都错，报错就指不到真位置。
    assert!(json::parse("{\"a\":\"x\ty\"}").is_err());
}

#[test]
fn a_duplicate_key_is_rejected() {
    let err = json::parse("{\"a\":1,\"a\":2}").expect_err("应当报错");
    assert!(err.what.contains("重复"), "{}", err.what);
}

#[test]
fn an_unknown_escape_is_rejected() {
    assert!(json::parse(r#"{"a":"\q"}"#).is_err());
}

#[test]
fn the_error_points_at_a_byte_offset() {
    let err = json::parse("{\"a\":}").expect_err("应当报错");
    assert!(err.offset > 0, "要有位置");
    assert!(err.to_string().contains("第"), "{}", err);
}

// ── 配置 ──────────────────────────────────────────────────────────────

const FULL: &str = r#"{
  "targets": [
    {
      "id": "media",
      "host": "nas",
      "share": "media",
      "mountpoint": "/mnt/media",
      "username": "someone",
      "interval": 30,
      "enabled": true,
      "intent": "unmounted",
      "auto_mount": false
    }
  ]
}"#;

fn one_target(text: &str) -> TargetConfig {
    let config = parse(text).expect("应当解析成功");
    assert_eq!(config.targets.len(), 1);
    config.targets.into_iter().next().expect("有一个")
}

#[test]
fn a_full_target_round_trips() {
    let target = one_target(FULL);
    assert_eq!(target.id, "media");
    assert_eq!(target.host, "nas");
    assert_eq!(target.share, "media");
    assert_eq!(target.mountpoint.to_string_lossy(), "/mnt/media");
    assert_eq!(target.username, "someone");
    assert_eq!(target.interval, Interval::Secs30);
    assert!(target.enabled);
    assert_eq!(target.intent, Intent::Unmounted);
    assert!(!target.auto_mount);
}

#[test]
fn only_the_four_identity_fields_are_required() {
    let target = one_target(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a"}]}"#,
    );
    assert_eq!(target.username, "", "缺省不带账号");
    assert_eq!(target.interval, Interval::Secs15, "缺省走快档");
    assert!(target.enabled);
    assert_eq!(target.intent, Intent::Mounted);
    assert!(target.auto_mount);
}

#[test]
fn a_misspelled_field_is_an_error_not_a_default() {
    // 这是本文件的主要防线：字段名写错被忽略，程序会拿默认值跑，而人以为配好了。
    let err = parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mount_point":"/mnt/a"}]}"#,
    )
    .expect_err("应当报错");
    assert!(err.contains("mount_point"), "{err}");
}

#[test]
fn an_unknown_top_level_field_is_an_error() {
    let err = parse(r#"{"targets":[],"extra":1}"#).expect_err("应当报错");
    assert!(err.contains("extra"), "{err}");
}

#[test]
fn missing_identity_fields_are_named() {
    for missing in ["id", "host", "share", "mountpoint"] {
        let json = match missing {
            "id" => r#"{"targets":[{"host":"h","share":"s","mountpoint":"/mnt/a"}]}"#,
            "host" => r#"{"targets":[{"id":"a","share":"s","mountpoint":"/mnt/a"}]}"#,
            "share" => r#"{"targets":[{"id":"a","host":"h","mountpoint":"/mnt/a"}]}"#,
            _ => r#"{"targets":[{"id":"a","host":"h","share":"s"}]}"#,
        };
        let err = parse(json).expect_err("应当报错");
        assert!(err.contains(missing), "错误里要点名 {missing}，实际：{err}");
    }
}

#[test]
fn an_empty_string_is_not_a_value() {
    let err = parse(r#"{"targets":[{"id":"a","host":"  ","share":"s","mountpoint":"/mnt/a"}]}"#)
        .expect_err("应当报错");
    assert!(err.contains("host"), "{err}");
}

#[test]
fn interval_accepts_positive_integer_seconds() {
    let target = one_target(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","interval":10}]}"#,
    );
    assert_eq!(target.interval, Interval::Custom(10));
    // 写成字符串仍算错：那说明人以为它是个标签而不是数字。
    assert!(parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","interval":"30"}]}"#
    )
    .is_err());
    // 0 与小数不是合法的秒数。
    assert!(parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","interval":0}]}"#
    )
    .is_err());
    assert!(parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","interval":1.5}]}"#
    )
    .is_err());
}

#[test]
fn intent_only_accepts_two_words() {
    let err = parse(
        r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a","intent":"maybe"}]}"#,
    )
    .expect_err("应当报错");
    assert!(err.contains("mounted"), "{err}");
}

#[test]
fn duplicate_ids_are_rejected() {
    // 时间线与诊断都靠 id 认人，重名之后两条记录分不开。
    let err = parse(
        r#"{"targets":[
            {"id":"a","host":"h","share":"s","mountpoint":"/mnt/a"},
            {"id":"a","host":"h2","share":"s2","mountpoint":"/mnt/b"}
        ]}"#,
    )
    .expect_err("应当报错");
    assert!(err.contains("重复"), "{err}");
}

#[test]
fn an_empty_target_list_is_allowed_for_editing() {
    // 删掉最后一条共享之后，配置文件里就是一个空表。这时界面还要能在这份文件上
    // 加回一条，所以空表是合法语法；「空表不能跑巡检」由 run 入口拦。
    let config = parse(r#"{"targets":[],"notify":false}"#).expect("空表应当读得出来");
    assert!(config.targets.is_empty());
    assert!(!config.notify, "空表不影响其它字段");
}

#[test]
fn window_controls_default_to_traffic_and_accept_caption() {
    let plain = parse(r#"{"targets":[]}"#).expect("空表也有效");
    assert_eq!(plain.window_controls, WindowControls::Traffic);

    let caption = parse(r#"{"window_controls":"caption","targets":[]}"#).expect("应当有效");
    assert_eq!(caption.window_controls, WindowControls::Caption);
}

#[test]
fn an_unknown_window_controls_value_is_refused() {
    let err = parse(r#"{"window_controls":"native","targets":[]}"#).unwrap_err();
    assert!(err.contains("traffic"), "{err}");
}

#[test]
fn a_display_name_is_optional_and_kept_verbatim() {
    let named = parse(
        r#"{"targets":[{"id":"a","name":"书房 NAS","host":"h","share":"s","mountpoint":"/mnt/a"}]}"#,
    )
    .expect("配置应当有效");
    assert_eq!(named.targets[0].name, "书房 NAS");

    let plain = parse(r#"{"targets":[{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a"}]}"#)
        .expect("配置应当有效");
    assert_eq!(plain.targets[0].name, "", "没填就是空串，显示时回落到共享名");
}

#[test]
fn the_top_level_must_be_an_object() {
    assert!(parse("[]").is_err());
    assert!(parse(r#""text""#).is_err());
}

#[test]
fn errors_from_the_parser_are_passed_through_with_position() {
    let err = parse("{\"targets\": [ }").expect_err("应当报错");
    assert!(err.contains("字节"), "{err}");
}

// ── 通知开关 ──────────────────────────────────────────────────────────

const ONE_TARGET: &str =
    r#"{"id":"a","host":"h","share":"s","mountpoint":"/mnt/a"}"#;

#[test]
fn a_missing_notify_key_means_on() {
    // 老配置文件里没有这一项。少写一个键就把提醒静音，等于把「掉线没人知道」当默认。
    let config = parse(&format!(r#"{{"targets":[{ONE_TARGET}]}}"#)).expect("应当解析成功");
    assert!(config.notify, "缺省应当是开的");
}

#[test]
fn notify_can_be_turned_off_explicitly() {
    let config =
        parse(&format!(r#"{{"notify":false,"targets":[{ONE_TARGET}]}}"#)).expect("应当解析成功");
    assert!(!config.notify);
}

#[test]
fn notify_must_be_a_boolean() {
    // 写成字符串 "false" 会被当成真值，用户以为自己关掉了。这条宁可报错。
    let err = parse(&format!(r#"{{"notify":"false","targets":[{ONE_TARGET}]}}"#))
        .expect_err("应当报错");
    assert!(err.contains("notify"), "{err}");
}

/// Windows 每个登录会话对同一台服务器只保留一套凭据；配置里两套用户名，
/// 第二条一定 1219，而且报错会指向密码，用户会去改一个本来正确的密码。
#[test]
fn one_server_may_only_have_one_username() {
    let err = parse(
        r#"{"targets":[
            {"id":"a","host":"nas","share":"media","mountpoint":"/mnt/a","username":"enosawa"},
            {"id":"b","host":"NAS","share":"archive","mountpoint":"/mnt/b","username":"Analyst"}
        ]}"#,
    )
    .expect_err("同一台服务器两套用户名应当被拒");
    assert!(err.contains("同一台服务器只能用一个账号"), "{err}");
    assert!(err.contains("enosawa") && err.contains("Analyst"), "{err}");
}

#[test]
fn the_same_username_on_one_server_is_fine() {
    let config = parse(
        r#"{"targets":[
            {"id":"a","host":"nas","share":"media","mountpoint":"/mnt/a","username":"enosawa"},
            {"id":"b","host":"nas","share":"archive","mountpoint":"/mnt/b","username":"enosawa"}
        ]}"#,
    )
    .expect("同一账号应当通过");
    assert_eq!(config.targets.len(), 2);
}

#[test]
fn a_disabled_target_does_not_force_the_same_username() {
    let config = parse(
        r#"{"targets":[
            {"id":"a","host":"nas","share":"media","mountpoint":"/mnt/a","username":"enosawa"},
            {"id":"b","host":"nas","share":"old","mountpoint":"/mnt/b","username":"Analyst","enabled":false}
        ]}"#,
    )
    .expect("停用的目标不参与挂载，不该拦住配置");
    assert_eq!(config.targets.len(), 2);
}

// ── 同步任务配置 ──────────────────────────────────────────────────────

const SYNC_FULL: &str = r#"{
  "targets": [],
  "sync": {
    "max_parallel_tasks": 3,
    "bandwidth_limit_mb": 2048,
    "tasks": [
      {
        "id": "docs",
        "name": "文档备份",
        "source": "/Users/me/Documents",
        "backend": "sftp",
        "host": "nas.lan",
        "port": 2222,
        "path": "/vol1/docs",
        "credential_host": "vault-host",
        "trigger": "interval",
        "interval": 1800,
        "tree": [
          { "path": "docs", "included": true, "dir": true },
          { "path": "docs/cache", "included": false, "dir": true },
          { "path": "docs/README.md", "included": true, "dir": false }
        ],
        "rules": { "include": ["*.md"], "exclude": ["*.tmp"] },
        "transfers": 16,
        "mode": "copy"
      }
    ]
  }
}"#;

#[test]
fn a_full_sync_section_round_trips() {
    let config = parse(SYNC_FULL).expect("应当解析成功");
    assert_eq!(config.sync.max_parallel_tasks, 3);
    assert_eq!(config.sync.bandwidth_limit_mb, 2048);
    assert_eq!(config.sync.tasks.len(), 1);
    let task = &config.sync.tasks[0];
    assert_eq!(task.id, "docs");
    assert_eq!(task.name, "文档备份");
    assert_eq!(task.source.to_string_lossy(), "/Users/me/Documents");
    assert_eq!(task.backend, SyncBackend::Sftp);
    assert_eq!(task.host, "nas.lan");
    assert_eq!(task.port, 2222);
    assert_eq!(task.path, "/vol1/docs");
    assert_eq!(task.credential_host, "vault-host");
    assert_eq!(task.trigger, SyncTrigger::Interval);
    assert_eq!(task.interval, Some(1800));
    assert_eq!(task.tree.len(), 3);
    assert_eq!(task.tree[0].path, "docs");
    assert!(task.tree[0].included);
    assert!(task.tree[0].dir);
    assert_eq!(task.tree[1].path, "docs/cache");
    assert!(!task.tree[1].included);
    assert!(task.tree[1].dir);
    assert_eq!(task.tree[2].path, "docs/README.md");
    assert!(task.tree[2].included);
    assert!(!task.tree[2].dir);
    assert_eq!(task.rules.include, ["*.md"]);
    assert_eq!(task.rules.exclude, ["*.tmp"]);
    assert_eq!(task.transfers, 16);
    assert_eq!(task.mode, SyncMode::Copy);
}

#[test]
fn a_config_without_a_sync_section_defaults_to_empty_sync() {
    let config = parse(r#"{"targets":[]}"#).expect("应当解析成功");
    assert!(config.sync.tasks.is_empty());
    assert_eq!(config.sync.max_parallel_tasks, 1);
    assert_eq!(config.sync.bandwidth_limit_mb, 0);
}

#[test]
fn a_minimal_sync_task_falls_back_to_safe_defaults() {
    let config = parse(
        r#"{"targets":[],"sync":{"tasks":[{
            "id":"a","source":"/tmp/src","backend":"smb","host":"nas","path":"share/x",
            "tree":[{"path":"/","included":true,"dir":true}]
        }]}}"#,
    )
    .expect("应当解析成功");
    let task = &config.sync.tasks[0];
    assert_eq!(task.name, "");
    assert_eq!(task.port, 445, "SMB 缺省端口");
    assert_eq!(task.credential_host, "nas", "凭据引用缺省同 host");
    assert_eq!(task.trigger, SyncTrigger::Manual);
    assert_eq!(task.interval, None);
    assert_eq!(task.transfers, 4);
    assert_eq!(task.mode, SyncMode::Copy);
    assert!(task.rules.include.is_empty());
    assert!(task.rules.exclude.is_empty());
    assert!(task.tree[0].dir, "缺省按目录处理");
}

#[test]
fn each_backend_has_its_own_default_port() {
    for (backend, expected) in [("webdav", 5006u16), ("sftp", 21u16)] {
        let text = format!(
            r#"{{"targets":[],"sync":{{"tasks":[{{
                "id":"a","source":"/tmp/src","backend":"{backend}","host":"nas","path":"p",
                "tree":[{{"path":"/","included":true,"dir":true}}]
            }}]}}}}"#
        );
        let config = parse(&text).expect("应当解析成功");
        assert_eq!(config.sync.tasks[0].port, expected, "{backend}");
    }
}

#[test]
fn unknown_keys_in_the_sync_section_are_rejected() {
    let cases = [
        r#"{"targets":[],"sync":{"bogus":1}}"#,
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}],"bogus":1}]}}"#,
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"bogus":1}]}]}}"#,
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}],"rules":{"bogus":[]}}]}}"#,
    ];
    for text in cases {
        let err = parse(text).expect_err("未知字段应当被拒");
        assert!(err.contains("bogus"), "{err}");
    }
}

#[test]
fn a_sync_task_without_a_source_dir_is_refused() {
    for text in [
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"  ","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
    ] {
        let err = parse(text).expect_err("缺源目录应当报错");
        assert!(err.contains("source"), "{err}");
    }
}

#[test]
fn a_sync_task_with_an_empty_selection_is_refused() {
    for text in [
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p"}]}}"#,
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[]}]}}"#,
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":false,"dir":true}]}]}}"#,
    ] {
        let err = parse(text).expect_err("空勾选应当报错");
        assert!(err.contains("勾选树") || err.contains("选中"), "{err}");
    }
}

#[test]
fn an_illegal_port_is_refused() {
    for bad in ["0", "70000", "-1", "445.5", "\"445\""] {
        let text = format!(
            r#"{{"targets":[],"sync":{{"tasks":[{{
                "id":"a","source":"/s","backend":"smb","host":"h","port":{bad},"path":"p",
                "tree":[{{"path":"x","included":true,"dir":true}}]
            }}]}}}}"#
        );
        let err = parse(&text).expect_err("非法端口应当报错");
        assert!(err.contains("port"), "{err}");
    }
}

#[test]
fn illegal_sync_combinations_are_refused() {
    let cases: [(&str, &str); 7] = [
        (
            r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"ftp","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
            "backend",
        ),
        (
            r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","trigger":"interval","tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
            "interval",
        ),
        (
            r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","transfers":17,"tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
            "transfers",
        ),
        (
            r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","transfers":0,"tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
            "transfers",
        ),
        (
            r#"{"targets":[],"sync":{"max_parallel_tasks":5,"tasks":[]}}"#,
            "max_parallel_tasks",
        ),
        (
            r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","mode":"sync","tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
            "copy",
        ),
        (
            r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","trigger":"realtime","interval":0,"tree":[{"path":"x","included":true,"dir":true}]}]}}"#,
            "interval",
        ),
    ];
    for (text, needle) in cases {
        let err = parse(text).expect_err("非法组合应当报错");
        assert!(err.contains(needle), "期望提到 `{needle}`，实际：{err}");
    }
}

#[test]
fn duplicate_sync_task_ids_are_rejected() {
    let err = parse(
        r#"{"targets":[],"sync":{"tasks":[
            {"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true,"dir":true}]},
            {"id":"a","source":"/t","backend":"smb","host":"h","path":"q","tree":[{"path":"y","included":true,"dir":true}]}
        ]}}"#,
    )
    .expect_err("重复 id 应当报错");
    assert!(err.contains("重复"), "{err}");
}

#[test]
fn a_tree_entry_without_dir_is_rejected_instead_of_guessed() {
    let err = parse(
        r#"{"targets":[],"sync":{"tasks":[{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{"path":"x","included":true}]}]}}"#,
    )
    .expect_err("缺 dir 应当报错");
    assert!(err.contains("dir"), "{err}");
}

#[test]
fn dangerous_or_malformed_custom_rules_are_refused() {
    let make = |rules: &str| {
        format!(
            r#"{{"targets":[],"sync":{{"tasks":[{{"id":"a","source":"/s","backend":"smb","host":"h","path":"p","tree":[{{"path":"x","included":true,"dir":true}}],"rules":{rules}}}]}}}}"#
        )
    };
    for (rules, needle) in [
        (r#"{"exclude":["**"]}"#, "排除全部"),
        (r#"{"exclude":["*"]}"#, "排除全部"),
        (r#"{"exclude":["/files/[abc"]}"#, "括号"),
        (r#"{"include":["a\\"]}"#, "转义"),
        (r#"{"exclude":["a\nb"]}"#, "控制字符"),
    ] {
        let err = parse(&make(rules)).expect_err("非法规则应当报错");
        assert!(err.contains(needle), "期望提到 `{needle}`，实际：{err}");
    }
    assert!(parse(&make(r#"{"include":["*.md"],"exclude":["*.tmp"]}"#)).is_ok());
}
