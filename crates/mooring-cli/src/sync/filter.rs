//! 勾选树与自定义规则翻译成 rclone `_filter.FilterRule` 有序数组。
//!
//! rclone 首条命中生效，所以顺序就是语义：预设硬排除必须最前，树显式排除先于树勾中，
//! 自定义规则只作用树未显式决定的条目，兜底排除必须最后。顺序改一位就是放行原来被排除的内容。

use crate::config::{SyncRules, SyncTask};

/// 预设排除清单是硬底线，树勾选与自定义规则都不能把它勾回来。
pub const PRESET_EXCLUDES: &[&str] = &[
    ".DS_Store",
    "Thumbs.db",
    // Windows 桌面/文件夹自带的系统文件与快捷方式：不需要进同步目标。
    "desktop.ini",
    "*.lnk",
    "node_modules",
    ".git",
    ".cache",
    "*.tmp",
    "System Volume Information/",
    "$RECYCLE.BIN/",
];

const FALLBACK_EXCLUDE: &str = "- **";

/// 把字面路径里的 glob 特殊字符转义，避免文件名里的 `*` 被当成通配符。
pub fn escape_filter_pattern(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[' | ']' | '{' | '}') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn clean_relative(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string()
}

/// 自定义规则基本校验：拒绝排除全部、明显语法错误与换行等控制字符。
pub fn validate_custom_rules(rules: &SyncRules) -> Result<(), String> {
    for (kind, list) in [("exclude", &rules.exclude), ("include", &rules.include)] {
        for expression in list {
            let trimmed = expression.trim();
            if trimmed.is_empty() {
                return Err("规则不能为空".to_string());
            }
            if trimmed.chars().any(char::is_control) {
                return Err(format!("规则 `{trimmed}` 含有控制字符"));
            }
            if kind == "exclude" {
                let normalized = trimmed.trim_matches('/').trim();
                if matches!(normalized, "**" | "*" | "**/*" | "*.*") {
                    return Err(format!("规则 `{trimmed}` 会排除全部内容"));
                }
            }
            let mut squares = 0i32;
            let mut braces = 0i32;
            let mut escaped = false;
            for ch in trimmed.chars() {
                if escaped {
                    escaped = false;
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '[' => squares += 1,
                    ']' => squares -= 1,
                    '{' => braces += 1,
                    '}' => braces -= 1,
                    _ => {}
                }
                if squares < 0 || braces < 0 {
                    return Err(format!("规则 `{trimmed}` 括号不匹配"));
                }
            }
            if escaped || squares != 0 || braces != 0 {
                return Err(format!("规则 `{trimmed}` 括号或转义不完整"));
            }
        }
    }
    Ok(())
}

fn push_unique(out: &mut Vec<String>, seen: &mut Vec<String>, rule: String) {
    if !seen.contains(&rule) {
        seen.push(rule.clone());
        out.push(rule);
    }
}

/// 按固定八层顺序生成过滤规则：
/// 1 预设硬排除 → 2 树显式排除 → 3 大小写冲突排除 → 4 树显式勾中（含父目录放行）
/// → 5 自定义排除 → 6 自定义包含 → 7 勾中目录继承内容 → 8 兜底排除。
pub fn build_filter_rules(task: &SyncTask, case_conflicts: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = Vec::new();

    for preset in PRESET_EXCLUDES {
        out.push(format!("- {preset}"));
    }

    for entry in task.tree.iter().filter(|entry| !entry.included) {
        let path = clean_relative(&entry.path);
        if path.is_empty() {
            continue;
        }
        out.push(format!("- /{}/**", escape_filter_pattern(&path)));
    }

    for conflict in case_conflicts {
        let path = clean_relative(conflict);
        if path.is_empty() {
            continue;
        }
        out.push(format!("- /{}", escape_filter_pattern(&path)));
    }

    for entry in task.tree.iter().filter(|entry| entry.included) {
        let path = clean_relative(&entry.path);
        if path.is_empty() {
            continue;
        }
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        for depth in 1..parts.len() {
            let parent = escape_filter_pattern(&parts[..depth].join("/"));
            push_unique(&mut out, &mut seen, format!("+ /{parent}/"));
        }
        let escaped = escape_filter_pattern(&path);
        if entry.dir {
            push_unique(&mut out, &mut seen, format!("+ /{escaped}/"));
        } else {
            push_unique(&mut out, &mut seen, format!("+ /{escaped}"));
        }
    }

    for rule in &task.rules.exclude {
        out.push(format!("- {}", rule.trim()));
    }
    for rule in &task.rules.include {
        out.push(format!("+ {}", rule.trim()));
    }

    for entry in task.tree.iter().filter(|entry| entry.included && entry.dir) {
        let path = clean_relative(&entry.path);
        if path.is_empty() {
            push_unique(&mut out, &mut seen, "+ /**".to_string());
            continue;
        }
        let escaped = escape_filter_pattern(&path);
        push_unique(&mut out, &mut seen, format!("+ /{escaped}/**"));
    }

    out.push(FALLBACK_EXCLUDE.to_string());
    out
}
