//! 界面拿到的形状。
//!
//! 核心的 `Entry` 不带配置（它只认序号），也不带序列化。这里把两者拼起来：序号换成
//! 配置里的 id，状态换成稳定的字符串，好让前端不必知道 Rust 的枚举长什么样。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use mooring_core::{Entry, Intent, MountOutcome, ProbeOutcome, State, Tick};

/// 一个目标在界面上的样子。
#[derive(Debug, Clone, Serialize)]
pub struct TargetView {
    pub id: String,
    /// 用户填的显示名；空串表示没填。界面编辑时要回填原值，不能用 label 代替。
    pub name: String,
    /// 面板上显示的名字：填了显示名就用它，否则回落到共享名。
    pub label: String,
    pub host: String,
    pub share: String,
    pub mount: String,
    /// 配置里的账户名。密码页拿它做默认值，免得用户再敲一遍。
    pub user: String,
    pub state: String,
    pub fails: u32,
    pub auths: u32,
    pub mounted: bool,
    pub busy: bool,
    pub probes: u32,
    /// 距下一次探针还有几秒。停手与解缆时为 `None`。
    pub next: Option<u64>,
    /// 最近一次探针的结论。还没探过时为 `None`。
    pub last: Option<String>,
    pub last_ms: Option<u64>,
    /// 最近一次挂载动作的结果。还没挂过时为 `None`。
    pub last_mount: Option<String>,
    /// 「已由别的程序挂在别处」时那个挂载点的路径。界面要把它原样写出来。
    pub elsewhere: Option<String>,
    /// 最近若干次探针耗时，最旧在前。
    pub series: Vec<u64>,
    pub interval: u64,
    pub auto_mount: bool,
    pub intent: String,
    /// 挂载点总量（字节）。读不到为 `None`——界面据此决定画不画容量环，
    /// 不能拿 0 顶上：0 会画成一个空环，看起来像盘是空的。
    pub total_bytes: Option<u64>,
    /// 当前账户可用的余量（字节）。
    pub free_bytes: Option<u64>,
}

/// 一份快照。
#[derive(Debug, Clone, Serialize)]
pub struct SnapshotView {
    pub version: String,
    pub platform: String,
    pub degraded: Option<String>,
    pub config_path: String,
    pub state_dir: String,
    /// 进程跑了多少秒。用来区分「刚起来」与「跑了很久」。
    pub uptime: u64,
    pub targets: Vec<TargetView>,
    /// 配置里有、但停用了的目标。它们不参与巡检，所以不进 `targets`——
    /// 但设置页必须看得见，否则用户不知道自己停过什么。
    pub disabled: Vec<TargetMeta>,
    /// 状态变化时是否弹系统通知。设置页的开关读它。
    pub notify: bool,
}

/// 时间线的一行。`at` 是毫秒时间戳，本地时间交给前端格式化——
/// 进程里没有时区数据库，自己算会算错。
#[derive(Debug, Clone, Serialize)]
pub struct TimelineRow {
    pub at: u64,
    pub host: String,
    pub share: String,
    /// `dropout` 或 `recovered`。
    pub what: String,
}

/// 时间线的一页：全机汇总加选定共享的最近若干条。
///
/// 汇总与列表是两种口径：汇总回答「这台机器断过几回」，列表回答「这一条共享最近怎么断的」。
#[derive(Debug, Clone, Default, Serialize)]
pub struct TimelineView {
    pub dropouts: usize,
    pub recoveries: usize,
    /// 平均恢复时长（毫秒）：只统计「断开后确实恢复」的配对，没有配对时为 `None`。
    pub recovery_avg_ms: Option<u64>,
    /// 按共享筛过、按时间倒序、最多 `limit` 条。
    pub rows: Vec<TimelineRow>,
}

/// 共享详情里的一行事件日志。`kind` 只用于分类与配色，`text` 是给人看的整句。
#[derive(Debug, Clone, Serialize)]
pub struct ShareLogRow {
    pub at: u64,
    pub kind: String,
    pub text: String,
}

/// 某台服务器上现有的一条 SMB 连接。`user` 是客户端实际用的身份。
#[derive(Debug, Clone, Serialize)]
pub struct HostSession {
    pub server: String,
    pub share: String,
    pub user: String,
}

/// 诊断的一步。
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub name: String,
    /// `ok` / `fail` / `skip` / `hang`。
    pub result: String,
    pub detail: String,
    pub cost: String,
}

/// 诊断结果。
#[derive(Debug, Clone, Serialize)]
pub struct DoctorView {
    pub target: String,
    pub host: String,
    pub steps: Vec<Step>,
    pub verdict: String,
    /// `ok` / `warn` / `bad`。
    pub tone: String,
}

/// 配置里跟着界面走的那几项。
///
/// 序列化按 camelCase：这个结构直接进了 `disabled` 数组，界面读的是 `autoMount` /
/// `interval`。不写这条就会漏成 `auto_mount`，界面上只剩默认值。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetMeta {
    pub id: String,
    /// 用户填的显示名；空串表示没填。
    pub name: String,
    pub host: String,
    pub share: String,
    pub mount: String,
    pub user: String,
    pub interval: u64,
    pub auto_mount: bool,
}

pub fn state_name(state: State) -> &'static str {
    match state {
        State::Moored => "moored",
        State::Adrift => "adrift",
        State::Hauling => "hauling",
        State::Snagged => "snagged",
        State::Unmoored => "unmoored",
    }
}

pub fn intent_name(intent: Intent) -> &'static str {
    match intent {
        Intent::Mounted => "mounted",
        Intent::Unmounted => "unmounted",
    }
}

/// 探针结论的统一叫法。界面靠它把「为什么不通」说清楚。
/// 挂载结果的名字。与探测结果分开：同一格里「探测通了」与「挂载失败了」是两件事。
pub fn mount_name(outcome: MountOutcome) -> &'static str {
    match outcome {
        MountOutcome::Ok => "ok",
        MountOutcome::AuthRejected => "auth",
        MountOutcome::NoCredential => "no-credential",
        MountOutcome::CredentialConflict => "credential-conflict",
        MountOutcome::Busy => "busy",
        MountOutcome::MountpointDirty => "dirty",
        MountOutcome::Timeout => "timeout",
        MountOutcome::Elsewhere(_) => "elsewhere",
        MountOutcome::Other(_) => "other",
    }
}

pub fn outcome_name(outcome: ProbeOutcome) -> &'static str {
    match outcome {
        ProbeOutcome::Ok => "ok",
        ProbeOutcome::AuthRejected => "auth",
        ProbeOutcome::ShareMissing => "share",
        ProbeOutcome::HostDown => "host",
        ProbeOutcome::Hung => "hang",
    }
}

/// 把核心的一行与配置的一行拼成界面的一行。
///
/// `now` 是执行层自己的时钟读数，`next` 由它换算：核心只给「该在哪个时刻探」，
/// 换算成「还有几秒」是显示的事。
pub fn target_view(
    entry: &Entry,
    meta: &TargetMeta,
    series: &[u64],
    now: Tick,
    intent: Intent,
) -> TargetView {
    let next = entry
        .next_probe
        .map(|at| {
            // 向上取整：还剩 0.4 秒时写「1 秒后」比写「0 秒后」诚实。
            let millis = now.until(at).as_millis() as u64;
            millis.div_ceil(1000)
        })
        .filter(|secs| *secs > 0);

    TargetView {
        id: meta.id.clone(),
        name: meta.name.clone(),
        label: if meta.name.trim().is_empty() {
            meta.share.clone()
        } else {
            meta.name.clone()
        },
        host: meta.host.clone(),
        share: meta.share.clone(),
        mount: crate::config_write::display_mountpoint(&meta.mount),
        user: meta.user.clone(),
        state: state_name(entry.state).to_string(),
        fails: entry.fails,
        auths: entry.auths,
        mounted: entry.mounted,
        busy: entry.busy,
        probes: entry.probes,
        next,
        last: entry.last.map(|outcome| outcome_name(outcome).to_string()),
        last_ms: entry.last_ms,
        last_mount: entry.last_mount.as_ref().map(|outcome| mount_name(outcome.clone()).to_string()),
        elsewhere: match entry.last_mount.as_ref() {
            Some(MountOutcome::Elsewhere(path)) => Some(path.clone()),
            _ => None,
        },
        series: series.to_vec(),
        interval: meta.interval,
        auto_mount: meta.auto_mount,
        intent: intent_name(intent).to_string(),
        total_bytes: entry.capacity.map(|c| c.total),
        free_bytes: entry.capacity.map(|c| c.free),
    }
}

/// 反馈页打开时的一次性数据。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackLoaded {
    pub kind: String,
    pub text: String,
    pub include_logs: bool,
    pub attachments: Vec<crate::feedback::Attachment>,
    /// 上次没送出去的包数。非零时界面给一个「同时补传」入口。
    pub pending: usize,
}

/// 提交前的预览。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackPreviewView {
    pub metadata_text: String,
    pub logs_text: String,
}

/// 提交结果。本地包一定写出来了，`uploaded` 说它有没有到接收端。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackOutcomeView {
    pub uploaded: bool,
    pub remote_id: Option<String>,
    pub local_id: String,
    pub package: String,
    pub error: Option<String>,
    pub warning: Option<String>,
}

/// 表单要存下来的那几项。附件由命令单独管理。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackDraftInput {
    pub kind: String,
    pub text: String,
    pub include_logs: bool,
}

/// 界面提交的同步任务表单。`port`/`interval`/`transfers` 为空表示用默认值。
#[derive(Debug, Clone, Deserialize)]
pub struct SyncTaskDraft {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub source: String,
    pub backend: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub path: String,
    #[serde(default)]
    pub credential_host: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub interval: Option<u64>,
    #[serde(default)]
    pub tree: Vec<SyncTreeDraft>,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub transfers: Option<u8>,
    #[serde(default)]
    pub max_parallel_tasks: Option<usize>,
    #[serde(default)]
    pub bandwidth_limit_mb: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SyncTreeDraft {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub included: bool,
    #[serde(default)]
    pub dir: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncTreeView {
    pub path: String,
    pub included: bool,
    pub dir: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncFailureView {
    pub path: String,
    pub reason: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncProgressView {
    pub state: String,
    pub message: String,
    pub at_ms: u64,
    pub bytes: u64,
    pub total_bytes: u64,
    pub speed: f64,
    /// 每秒一次的原始速度采样（字节/秒），最近 60 个点。
    pub speed_samples: Vec<u64>,
    /// 本次尝试已运行毫秒数。
    pub elapsed_ms: u64,
    pub transfers: u64,
    pub total_transfers: u64,
    pub errors: u64,
    pub eta_secs: Option<u64>,
    pub failures: Vec<SyncFailureView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncTaskView {
    pub id: String,
    pub name: String,
    pub source: String,
    pub backend: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub credential_host: String,
    pub trigger: String,
    pub interval: Option<u64>,
    pub tree: Vec<SyncTreeView>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub transfers: u8,
    pub mode: String,
    pub host_keys_ready: bool,
    pub webdav_cert_ready: bool,
    pub progress: Option<SyncProgressView>,
    pub realtime_unavailable: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncSnapshotView {
    pub tasks: Vec<SyncTaskView>,
    pub max_parallel_tasks: usize,
    pub bandwidth_limit_mb: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncHistoryRow {
    pub run_id: u64,
    pub at_ms: u64,
    pub result: String,
    pub bytes: u64,
    pub files: u64,
    pub failures: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncLogRow {
    pub run_id: u64,
    pub at_ms: u64,
    pub kind: String,
    pub path: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncConflictRenameView {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncDetailView {
    pub history: Vec<SyncHistoryRow>,
    pub logs: Vec<SyncLogRow>,
    pub conflict_groups: Vec<Vec<String>>,
    pub conflict_renames: Vec<SyncConflictRenameView>,
    pub skipped_dirs: Vec<String>,
}

/// 目标端已有同名差异项的源端元信息：界面切换冲突策略时按修改时间与大小直接重算覆盖数与字节。
#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncPreviewOverwriteView {
    pub modified_ms: u64,
    pub size: u64,
}

/// 预览时两侧目录对比的结果；目标非空时界面按它显示新增 / 覆盖 / 相同跳过 / 目标独有。
#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncPreviewDiffView {
    pub target_files: u64,
    pub same_name: u64,
    pub new_files: u64,
    pub new_bytes: u64,
    pub same_files: u64,
    pub target_only: u64,
    pub overwrite: Vec<SyncPreviewOverwriteView>,
}

use crate::sync::conflict::{OverwriteEntry, PreviewDiff};

impl From<PreviewDiff> for SyncPreviewDiffView {
    fn from(diff: PreviewDiff) -> Self {
        SyncPreviewDiffView {
            target_files: diff.target_files,
            same_name: diff.same_name,
            new_files: diff.new_files,
            new_bytes: diff.new_bytes,
            same_files: diff.same_files,
            target_only: diff.target_only,
            overwrite: diff
                .overwrite
                .into_iter()
                .map(|item: OverwriteEntry| SyncPreviewOverwriteView {
                    modified_ms: item.modified_ms,
                    size: item.size,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncRunReportView {
    pub status: String,
    pub attempts: u32,
    pub bytes: u64,
    pub files: u64,
    pub failures: Vec<SyncFailureView>,
    pub message: String,
    pub preview_required: bool,
    pub preview_diff: Option<SyncPreviewDiffView>,
    /// 预览两侧对比没跑成时的可读原因，界面要显式提示而不是继续假装目标为空。
    pub preview_diff_error: Option<String>,
    /// 首次执行、目标存在同名文件且尚未选过同名文件处理方式：界面需要弹选择浮层。
    pub conflict_choice_required: bool,
    /// 已持久化的同名文件处理方式；未选过则为空，界面按默认比较处理。
    pub conflict_policy: Option<String>,
    pub conflict_cutoff_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncSaveResult {
    pub warning: Option<String>,
    pub conflict_groups: Vec<Vec<String>>,
    pub conflict_renames: Vec<SyncConflictRenameView>,
    pub skipped_dirs: Vec<String>,
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncHostKeyView {
    pub key_type: String,
    pub key: String,
    pub fingerprint: String,
    pub line: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncDirEntryView {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncCredentialHintView {
    pub user: String,
    pub has_password: bool,
}

/// 同步表单的历史输入：主机提示、按协议分组的端口提示、各协议最近一次执行成功的端口。
#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncFormHistoryView {
    pub hosts: Vec<String>,
    pub ports: BTreeMap<String, Vec<u16>>,
    pub last_success_ports: BTreeMap<String, u16>,
}

/// 远端目录浏览请求：使用表单当前填写但尚未保存的连接信息与凭据。
#[derive(Debug, Clone, Deserialize)]
pub struct SyncRemoteBrowseDraft {
    pub backend: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub credential_host: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncRemoteEntryView {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncRemoteDirsView {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<SyncRemoteEntryView>,
    /// 起始路径被规整（如 SMB 误填绝对路径）时的提示，界面在列表上方展示。
    pub notice: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncWebdavCertView {
    pub host: String,
    pub port: u16,
    pub subject: String,
    pub fingerprint: String,
    pub not_after: String,
    pub pem: String,
    /// 证书 SAN 是否覆盖当前 host，仅供展示参考；信任判定按指纹，不再看 SAN。
    pub host_covered: bool,
}
