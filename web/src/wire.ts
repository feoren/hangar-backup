// Made from the types in crates/hangar-backup-protocol. Do not change it by hand:
// HANGAR_BACKUP_WRITE_WIRE=1 cargo test -p hangar-backup-protocol --test web_types
//
// Names and shapes are those of the JSON; what they mean stands there. A type is what the server
// sends; one whose name ends in `Request`, or that the server only reads, is what it takes. Every
// number is a `number`: beyond 2^53, as in `modified_ns`, it is rounded.

export const MAX_CHANNELS = 10;
export const MAX_DELETE = 1000;
export const MAX_KEEP_CHARS = 100;
export const MAX_LOCK_DAYS = 365;
export const MAX_MEMBER_NAME_CHARS = 40;
export const MAX_RESTORE_PATHS = 1000;
export const MAX_SEARCH_CHARS = 255;
export const SECRET_KEPT = "********";

export const Target = [
  "windows-x86_64",
  "windows-aarch64",
  "linux-x86_64",
  "linux-aarch64",
  "macos-x86_64",
  "macos-aarch64",
] as const;
export type Target = (typeof Target)[number];

// admin.rs

export interface ErrorBody {
  code: string;
  message: string;
  until?: number;
}

export const SessionState = ["setup", "signed_out", "signed_in"] as const;
export type SessionState = (typeof SessionState)[number];

export interface SessionInfo {
  state: SessionState;
  server_version: string | null;
  recovery_key_saved: boolean;
  role: Role | null;
  name: string | null;
  has_members: boolean;
}

export interface SignedIn {
  secret: string;
}

export interface TicketRequest {
  address: string;
}

export interface Ticket {
  ticket: string;
}

export interface SetupRequest {
  setup_code: string;
  password: string;
}

export interface PasswordRequest {
  password: string;
}

export interface PasswordChange {
  old: string;
  new: string;
  code?: string | null;
}

export interface DeviceName {
  name: string;
}

export interface Device {
  id: number;
  name: string;
  platform: Platform;
  os_version: string;
  agent_version: string;
  enrolled_at: number;
  last_seen_at: number | null;
  online: boolean;
  can_keep_both: boolean;
  can_image: boolean;
  can_disks: boolean;
  can_hooks: boolean;
  can_limit: boolean;
  can_folders: boolean;
  can_drives: boolean;
  can_try: boolean;
  can_no_links: boolean;
  detached: boolean;
  limits: DeviceLimits;
  can_pause: boolean;
  pause: Pause | null;
  can_wake: boolean;
  wake: boolean;
  quota: Quota | null;
  update: AgentUpdate | null;
  can_measure: boolean;
  look: DeviceLook;
}

export interface Enrollment {
  invite: string;
  expires_at: number;
}

export interface Downloads {
  targets: Target[];
  pin: string | null;
  fingerprint: string | null;
}

export interface InstallerRequest {
  invite: string;
}

export interface Run {
  id: number;
  job_id: number;
  job_name: string;
  device_id: number;
  device_name: string;
  kind: BackupKind;
  trigger: Trigger;
  state: RunState;
  started_at: number;
  finished_at: number | null;
  stats: RunStats;
  current_path: string | null;
  expected?: Expected;
  held?: boolean;
  postponed?: boolean;
  message: string | null;
  restorable: boolean;
  image?: boolean;
  kept: string | null;
  locked_until?: number;
  damaged?: boolean;
}

export interface Expected {
  files: number;
  bytes: number;
  heard_ms: number;
}

export type RunDetails = Run & {
  reason?: Reason;
  warnings: Warning[];
};

export interface SnapshotFolder {
  entries: SnapshotEntry[];
  next: string | null;
}

export type SnapshotEntry = SnapshotEntryKind & {
  path: string;
  name: string;
  modified_ns: number;
};

export type SnapshotEntryKind =
  | { type: "file"; size: number }
  | { type: "directory" }
  | { type: "symlink"; target: string };

export interface SnapshotSearch {
  entries: SnapshotEntry[];
  next: string | null;
}

export interface RestoreRequest {
  device_id?: number | null;
  paths: string[];
  target: RestoreTarget;
  existing: Existing;
  copy_label?: string | null;
  offset_minutes?: number;
}

export interface ImageRestoreRequest {
  device_id?: number | null;
  target: string;
  overwrite?: boolean;
  disk?: DiskId | null;
}

export interface RunJobRequest {
  kind: BackupKind;
}

export interface CommandStatus {
  id: number;
  result: CommandResult | null;
}

export interface Restore {
  id: number;
  snapshot_id: number;
  job_name: string;
  snapshot_at: number;
  device_id: number;
  device_name: string;
  ordered_at: number;
  state: RunState;
  kept: number;
  progress: RestoreProgress | null;
  rescue: boolean;
  rescue_disk?: DiskId;
}

export interface RestoreProgress {
  files: number;
  bytes: number;
  kept: number;
  failed: number;
  total_files: number | null;
  total_bytes: number | null;
}

export interface BrowseRequest {
  path?: string | null;
}

export interface BrowseResponse {
  entries: BrowseEntry[];
  more: boolean;
}

export interface Overview {
  snapshots: number;
  source_bytes: number;
  stored_bytes: number | null;
  free_bytes: number | null;
  sweep_blocked: SweepBlocked | null;
  retention_held: boolean;
  waiting: WaitingRun[];
  running: Run[];
  latest: Run[];
  history: PastRun[];
  alarms: Alarm[];
  concerns: Concern[];
}

export interface DayFigures {
  day: number;
  device_id: number;
  succeeded: number;
  warnings: number;
  failed: number;
  bytes_uploaded: number;
}

export interface SweepBlocked {
  snapshot_id: number | null;
}

export interface WaitingRun {
  command_id: number;
  job_id: number;
  kind: BackupKind;
  taken: boolean;
}

export interface PastRun {
  id: number;
  job_id: number;
  kind: BackupKind;
  state: RunState;
  started_at: number;
  restorable: boolean;
  files_skipped: number;
  damaged?: boolean;
  postponed?: boolean;
}

export interface RecoveryKey {
  key: string;
}

// agent.rs

export const Platform = ["windows", "linux", "macos"] as const;
export type Platform = (typeof Platform)[number];

export interface DeviceLimits {
  upload_kib_per_second: number | null;
  wait_on_battery: boolean;
  wait_on_metered: boolean;
}

export type RestoreTarget =
  | { type: "original" }
  | { type: "folder"; path: string }
  | { type: "moved"; from: string; to: string };

export const Existing = ["keep", "overwrite", "keep_both"] as const;
export type Existing = (typeof Existing)[number];

export type CommandResult =
  | { result: "done" }
  | { result: "browsed"; entries: BrowseEntry[]; more: boolean }
  | {
      result: "restored";
      files: number;
      bytes: number;
      kept: number;
      failed: number;
      warnings: Warning[];
    }
  | { result: "failed"; message: string; reason?: Reason; warnings: Warning[] }
  | { result: "cancelled" }
  | { result: "folders"; folders: KnownFolder[]; drives: Drive[] }
  | { result: "disks"; disks: DiskInfo[] }
  | { result: "measured"; answer: MeasureAnswer }
  | { result: "covered"; unreadable: number; partial: boolean };

export interface BrowseEntry {
  path: string;
  name: string;
  is_folder: boolean;
  size: number | null;
}

// disk.rs

export interface DiskId {
  serial: string;
  bytes: number;
}

export const DiskRefusal = [
  "no_identity",
  "in_use",
  "system",
  "read_only",
  "unsupported",
  "encrypted_locked",
  "no_rights",
  "partition_table",
] as const;
export type DiskRefusal = (typeof DiskRefusal)[number];

export interface DiskPartition {
  number: number;
  offset: number;
  bytes: number;
  file_system: string | null;
  mounts: string[];
}

export interface DiskInfo {
  path: string;
  model: string;
  id: DiskId;
  sector: number;
  removable: boolean;
  system: boolean;
  partitions: DiskPartition[];
  no_backup?: DiskRefusal;
  no_restore?: DiskRefusal;
}

export interface DiskList {
  disks: DiskInfo[];
}

export interface RescueCodeRequest {
  password: string;
  code?: string | null;
}

export interface RescueCode {
  code: string;
  expires_ms: number;
}

export interface ImagePartition {
  number: number;
  bytes: number;
  file_system: string | null;
  label: string | null;
  readable: boolean;
}

export interface ImagePartitions {
  partitions: ImagePartition[];
}

export const ImageEntryKind = ["folder", "file", "link", "other"] as const;
export type ImageEntryKind = (typeof ImageEntryKind)[number];

export const ImageUnreadable = [
  "compressed",
  "encrypted",
  "link",
  "damaged",
  "unsupported",
] as const;
export type ImageUnreadable = (typeof ImageUnreadable)[number];

export interface ImageEntry {
  name: string;
  kind: ImageEntryKind;
  size: number | null;
  modified_ms: number | null;
  unreadable?: ImageUnreadable;
}

export interface ImageEntries {
  entries: ImageEntry[];
  next: string | null;
}

// ease.rs

export interface TrialSettings {
  every_days: number | null;
}

export interface TrialStatus {
  settings: TrialSettings;
  jobs: TrialResult[];
}

export interface TrialResult {
  job_id: number;
  snapshot_id: number;
  finished_at: number;
  files: number;
  bytes: number;
  failed: number;
  message: string | null;
  reason?: Reason;
}

export interface ChangesPage {
  changes: Change[];
  next: string | null;
}

export type Change = SnapshotEntryKind & {
  path: string;
  what: ChangeKind;
  size_before: number | null;
  modified_ns: number;
};

export const ChangeKind = ["added", "changed", "removed"] as const;
export type ChangeKind = (typeof ChangeKind)[number];

export interface DeviceSearch {
  found: FoundFile[];
  next: string | null;
  searched: number;
  total: number;
  incomplete: boolean;
}

export type FoundFile = SnapshotEntryKind & {
  path: string;
  modified_ns: number;
  snapshot_id: number;
  job_id: number;
  backed_up_at: number;
  in_newest: boolean;
};

export interface MoveRequest {
  to_device: number;
  jobs: number[];
  folder?: MovedFolder | null;
  restore: boolean;
  request_id: string;
}

export interface MovedFolder {
  from: string;
  to: string;
}

export interface MoveAnswer {
  jobs: number[];
  restores: number[];
}

export type ListedJob = Job & {
  held?: HeldJob;
};

export const HeldJob = ["restoring", "restore_failed"] as const;
export type HeldJob = (typeof HeldJob)[number];

export interface Suggestions {
  seen_ms: number;
  folders: SuggestedFolder[];
  drives: SuggestedDrive[];
}

export type SuggestedFolder = KnownFolder & {
  covered: boolean;
  hidden: boolean;
};

export type SuggestedDrive = Drive & {
  covered: boolean;
  hidden: boolean;
};

export interface HiddenSuggestions {
  hide: string[];
  show: string[];
}

export interface KnownFolder {
  kind: FolderKind;
  path: string;
  user: string;
  exclude: string[];
}

export const FolderKind = [
  "documents",
  "pictures",
  "desktop",
  "music",
  "videos",
  "browser",
  "saved_games",
] as const;
export type FolderKind = (typeof FolderKind)[number];

export interface Drive {
  path: string;
  label: string | null;
  volume: string | null;
  removable: boolean;
  system: boolean;
  size: number;
  free: number;
}

export interface LargeFolders {
  snapshot_id: number;
  items: LargeItem[];
  total_bytes: number;
}

export interface LargeItem {
  path: string;
  is_folder: boolean;
  bytes: number;
  files: number;
}

export interface QuotaRequest {
  bytes?: number | null;
}

export interface Quota {
  bytes: number | null;
  used_bytes: number;
  measured_ms: number | null;
}

export interface WeeklyReport {
  weekday: number;
  hour: number;
  offset_minutes: number;
}

export interface PauseRequest {
  minutes?: number | null;
}

export interface Pause {
  since_ms: number;
  until_ms: number | null;
  by: PausedBy;
}

export const PausedBy = ["admin", "device"] as const;
export type PausedBy = (typeof PausedBy)[number];

export interface WakeRequest {
  wake: boolean;
}

export interface AgentUpdate {
  version: string;
  order: UpdateOrder | null;
}

export type UpdateOrder =
  | { state: "waiting" }
  | { state: "failed"; at_ms: number; reason: Reason | null };

// job.rs

export const BackupKind = ["full", "incremental", "differential"] as const;
export type BackupKind = (typeof BackupKind)[number];

export const Method = ["incremental", "differential"] as const;
export type Method = (typeof Method)[number];

export interface Schedule {
  kind: BackupKind;
  weekdays: number[];
  minute: number;
}

export interface Retention {
  keep_last: number | null;
  keep_days: number | null;
}

export interface ImageSettings {
  source: string;
  disk?: DiskId;
}

export interface Hooks {
  before: string | null;
  after: string | null;
}

export interface JobSettings {
  name: string;
  enabled: boolean;
  method: Method;
  paths: string[];
  excludes: string[];
  schedules: Schedule[];
  retention: Retention;
  image?: ImageSettings;
  hooks?: Hooks;
  on_connect?: OnConnect;
}

export interface OnConnect {
  volume: string;
  every_hours: number;
}

export type Job = JobSettings & {
  id: number;
  device_id: number;
};

export const Trigger = ["schedule", "manual", "local", "connected"] as const;
export type Trigger = (typeof Trigger)[number];

export const RunState = ["running", "succeeded", "warnings", "failed", "cancelled"] as const;
export type RunState = (typeof RunState)[number];

export interface RunStats {
  files: number;
  folders: number;
  bytes: number;
  files_read: number;
  bytes_read: number;
  bytes_uploaded: number;
  files_skipped: number;
}

export interface Warning {
  path: string;
  message: string;
  reason?: Reason;
}

export interface Reason {
  code: string;
  detail?: string;
}

// measure.rs

export interface MeasureRequest {
  paths: string[];
  excludes: string[];
  groups?: PatternGroup[];
}

export interface PatternGroup {
  id: string;
  patterns: string[];
}

export interface MeasureAnswer {
  files: number;
  bytes: number;
  unreadable: number;
  partial: boolean;
  groups: GroupSize[];
  bytes_per_second: number | null;
}

export interface GroupSize {
  id: string;
  files: number;
  bytes: number;
}

export interface CoverRequest {
  path: string;
}

export interface CoverAnswer {
  files: number;
  bytes: number;
  covered: number;
  unreadable: number;
  partial: boolean;
  uncovered: Uncovered[];
  snapshots: CoveringSnapshot[];
}

export interface Uncovered {
  path: string;
  size: number;
  why: UncoveredWhy;
}

export const UncoveredWhy = ["missing", "changed", "unreadable"] as const;
export type UncoveredWhy = (typeof UncoveredWhy)[number];

export interface CoveringSnapshot {
  snapshot_id: number;
  job_id: number;
  job_name: string;
  backed_up_at: number;
  kept: boolean;
}

// passkey.rs

export interface Passkeys {
  host: string | null;
  keys: Passkey[];
}

export interface Passkey {
  id: number;
  name: string;
  created_at: number;
  last_used_at: number | null;
}

export interface PasskeyCreation {
  challenge: string;
  host: string;
  user_handle: string;
  user_name: string;
  exclude: string[];
}

export interface NewPasskey {
  name: string;
  credential: string;
  client_data: string;
  authenticator_data: string;
  public_key: string;
  algorithm: number;
}

export interface PasskeyChallenge {
  challenge: string;
  host: string;
}

export interface PasskeyLogin {
  credential: string;
  client_data: string;
  authenticator_data: string;
  signature: string;
}

// people.rs

export const Role = ["admin", "member"] as const;
export type Role = (typeof Role)[number];

export interface SignInRequest {
  name?: string | null;
  password: string;
  code?: string | null;
}

export const MemberState = ["invited", "active", "locked"] as const;
export type MemberState = (typeof MemberState)[number];

export interface Member {
  id: number;
  name: string;
  state: MemberState;
  devices: number[];
  second_factor: boolean;
  last_seen_at: number | null;
  invited_until: number | null;
}

export interface MemberSettings {
  name: string;
  devices: number[];
}

export interface MemberInvite {
  member_id: number;
  code: string;
  expires_at: number;
}

export interface MemberLock {
  locked: boolean;
}

export interface JoinRequest {
  code: string;
  password: string;
}

export const Deed = [
  "signed_in",
  "sign_in_failed",
  "password_changed",
  "second_factor_on",
  "second_factor_off",
  "downloaded",
  "restored",
  "member_added",
  "member_changed",
  "member_invited",
  "member_locked",
  "member_unlocked",
  "member_removed",
  "backups_deleted",
  "job_deleted",
  "device_deleted",
  "device_detached",
  "lock_raised",
  "lock_lowering",
  "lock_lowering_withdrawn",
  "notices_changed",
  "rescue_code",
  "rescue_session",
  "rescue_read",
  "rescue_restored",
  "rescue_failed",
  "rescue_ended",
  "code_missing",
  "copy_changed",
  "copy_weakened",
  "retention_shortened",
  "job_narrowed",
  "job_off",
  "device_paused",
  "quota_set",
  "check_changed",
  "alarm_dismissed",
  "drill_done",
  "backup_released",
  "device_invited",
  "device_added",
  "trials_off",
  "trials_changed",
  "retention_resumed",
  "share_created",
  "share_ended",
  "share_used",
  "passkey_added",
  "passkey_removed",
  "exported",
] as const;
export type Deed = (typeof Deed)[number];

export const Actor = ["admin", "member", "stick", "guest"] as const;
export type Actor = (typeof Actor)[number];

export interface Activity {
  id: number;
  at: number;
  role: Actor;
  member: string | null;
  deed: Deed;
  about: string | null;
  count: number | null;
  address?: string;
}

export interface LockRequest {
  days?: number | null;
  password?: string | null;
  code?: string | null;
}

export interface LockStatus {
  days: number | null;
  lowering: LockLowering | null;
  locked: number;
}

export interface LockLowering {
  days: number | null;
  from: number;
}

// share.rs

export interface ShareRequest {
  path: string;
  valid_hours: number;
  max_downloads?: number | null;
  password?: string | null;
}

export interface NewShare {
  id: number;
  token: string;
  expires_ms: number;
}

export interface Share {
  id: number;
  snapshot_id: number;
  device_name: string;
  job_name: string;
  path: string;
  size: number;
  folder: boolean;
  has_password: boolean;
  created_ms: number;
  expires_ms: number;
  downloads: number;
  max_downloads: number | null;
}

export interface ShareTokenRequest {
  token: string;
  password?: string | null;
}

export interface SharedFile {
  name: string;
  size: number;
  folder: boolean;
  expires_ms: number;
  downloads_left: number | null;
}

// upkeep.rs

export interface DrillStatus {
  every_days: number | null;
  last_at: number | null;
  due_at: number | null;
  done: DrillStep[];
  skipped: DrillStep[];
}

export const DrillStep = ["key", "copy", "restore", "stick", "sheet"] as const;
export type DrillStep = (typeof DrillStep)[number];

export interface DrillSettings {
  every_days: number | null;
}

export interface DrillDone {
  step: DrillStep;
  skipped: boolean;
}

export interface DrillKey {
  recovery_key: string;
}

export interface ServerUpdate {
  looks: boolean;
  checked_at: number | null;
  failed: boolean;
  newer: string | null;
  build: number | null;
}

export interface ServerUpdateSettings {
  looks: boolean;
}

export interface DeviceLook {
  group: string | null;
  icon: DeviceIcon;
  color: DeviceColor;
  position: number;
}

export const DeviceIcon = [
  "computer",
  "laptop",
  "server",
  "home",
  "work",
  "game",
  "media",
] as const;
export type DeviceIcon = (typeof DeviceIcon)[number];

export const DeviceColor = ["none", "red", "orange", "green", "teal", "blue", "violet"] as const;
export type DeviceColor = (typeof DeviceColor)[number];

export interface ExportRequest {
  path?: string | null;
  password: string;
  offset_minutes?: number;
}

export interface ExportTicket {
  ticket: string;
  name: string;
}

// watch.rs

export const NoticeEvent = [
  "backup_failed",
  "backup_gaps",
  "backup_overdue",
  "mass_change",
  "store_damaged",
  "copy_failed",
  "disk_low",
  "trial_failed",
  "quota_near",
  "folder_empty",
  "nothing_new",
  "server_update",
  "drill_due",
  "lock_lowering",
  "lock_raised",
  "clock_jumped",
  "rescue_code",
  "rescue_used",
  "password_known",
  "member_added",
  "backups_deleted",
  "copy_weakened",
  "backups_weakened",
  "member_access",
  "device_added",
  "trials_off",
  "passkey_added",
  "share_created",
  "notices_changed",
  "weekly",
] as const;
export type NoticeEvent = (typeof NoticeEvent)[number];

export interface NoticeSettings {
  channels: NoticeChannel[];
  events: NoticeEvent[];
  overdue_days: number;
  language: string;
  weekly: WeeklyReport | null;
}

export type NoticeChannel =
  | {
      type: "mail";
      host: string;
      port: number;
      security: MailSecurity;
      user: string | null;
      password: string | null;
      from: string;
      to: string[];
    }
  | { type: "ntfy"; url: string; topic: string; token: string | null }
  | { type: "webhook"; url: string };

export const MailSecurity = ["tls", "starttls"] as const;
export type MailSecurity = (typeof MailSecurity)[number];

export interface NoticeTest {
  errors: (string | null)[];
}

export interface CheckSettings {
  every_days: number | null;
}

export interface CheckStatus {
  settings: CheckSettings;
  running: CheckProgress | null;
  last: CheckResult | null;
}

export interface CheckProgress {
  started_at: number;
  checked: number;
  total: number;
}

export interface CheckResult {
  started_at: number;
  finished_at: number;
  checked: number;
  bytes: number;
  repaired: number;
  damaged: number;
  snapshots: number[];
}

export type CopyTarget =
  | { type: "folder" }
  | {
      type: "s3";
      endpoint: string;
      region: string;
      bucket: string;
      prefix: string;
      access_key: string;
      secret_key: string;
    };

export interface CopySettings {
  target: CopyTarget | null;
  keep_deleted_days: number;
}

export interface CopyLowering {
  days: number;
  from: number;
}

export interface CopyStatus {
  settings: CopySettings;
  lowering: CopyLowering | null;
  folder_available: boolean;
  running: CheckProgress | null;
  looking: boolean;
  complete_at: number | null;
  snapshots: number;
  error: CopyError | null;
}

export const CopyError = [
  "not_prepared",
  "foreign",
  "unreachable",
  "refused",
  "full",
  "failed",
] as const;
export type CopyError = (typeof CopyError)[number];

export interface Alarm {
  id: number;
  job_id: number;
  at: number;
  changed: number;
  removed: number;
  total: number;
  before: number | null;
}

export interface Concern {
  id: number;
  job_id: number;
  at: number;
  what: ConcernKind;
  path: string | null;
}

export const ConcernKind = ["folder_empty", "nothing_new"] as const;
export type ConcernKind = (typeof ConcernKind)[number];

export interface KeepRequest {
  label: string;
}

export interface DeleteSnapshots {
  ids: number[];
}

export interface DeletedSnapshots {
  deleted: number[];
  refused: RefusedDelete[];
}

export interface RefusedDelete {
  id: number;
  reason: RefusedReason;
}

export const RefusedReason = ["restoring", "kept", "locked"] as const;
export type RefusedReason = (typeof RefusedReason)[number];

export interface StorageFigures {
  days: StorageDay[];
  jobs: JobStorage[];
}

export interface StorageDay {
  day: number;
  stored_bytes: number;
  free_bytes: number | null;
}

export interface JobStorage {
  job_id: number;
  device_id: number;
  snapshots: number;
  latest_bytes: number;
  bytes_uploaded: number;
}

export interface FileVersions {
  versions: FileVersion[];
  more: boolean;
}

export interface FileVersion {
  snapshot_id: number;
  job_id: number;
  backed_up_at: number;
  size: number;
  modified_ns: number;
}

export interface SecondFactor {
  enabled: boolean;
  recovery_codes_left: number;
}

export interface SecondFactorSecret {
  secret: string;
  uri: string;
}

export interface SecondFactorCode {
  code: string;
}

export interface RecoveryCodes {
  codes: string[];
}

export interface LoginRequest {
  password: string;
  code?: string | null;
}

export interface HookList {
  names: string[];
  folder: string;
}
