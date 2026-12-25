//! The codes a [`crate::Reason`] can have. The web interface has a sentence for each in every language.

/// The server ended the run: nothing came from the device for ten minutes.
pub const SILENT: &str = "silent";
/// The server ended the run when it started: it had stopped in the middle of it.
pub const SERVER_STOPPED: &str = "server_stopped";
/// The agent or the computer stopped in the middle of the run; it begins anew by itself.
pub const AGENT_STOPPED: &str = "agent_stopped";
/// The program before the backup failed; `detail` is its exit code.
pub const HOOK_BEFORE_EXIT: &str = "hook_before_exit";
/// The program after the backup failed; `detail` is its exit code. Every file is in the backup.
pub const HOOK_AFTER_EXIT: &str = "hook_after_exit";
/// The drive has another letter than the paths of the job; `detail` is the letter it has. The run
/// fails, or has this as a warning when it backed up other paths.
pub const DRIVE_MOVED: &str = "drive_moved";

/// The admin cancelled the run.
pub const CANCELLED: &str = "cancelled";
/// The server could not be reached or did not answer; `detail` is what failed.
pub const SERVER_UNREACHABLE: &str = "server_unreachable";
/// The server did not accept the end of the run; `detail` is what it said.
pub const RUN_REJECTED: &str = "run_rejected";
/// Something in the agent itself did not work; `detail` says what.
pub const AGENT_FAILED: &str = "agent_failed";
/// An exclude pattern of the job cannot be used. Only from agents before 0.2.0.
pub const PATTERN_UNUSABLE: &str = "pattern_unusable";
/// None of the paths of the job could be read completely.
pub const NOTHING_READABLE: &str = "nothing_readable";
/// Every path of the job is a folder with nothing in it: emptied, or a drive that is not there.
pub const ALL_EMPTY: &str = "all_empty";
/// The source of the image could not be read; `detail` is why.
pub const IMAGE_UNREADABLE: &str = "image_unreadable";
/// The program before the backup could not be run or did not end in time; `detail` is why.
pub const HOOK_BEFORE_FAILED: &str = "hook_before_failed";
/// The program after the backup could not be run or did not end in time; `detail` is why.
pub const HOOK_AFTER_FAILED: &str = "hook_after_failed";
/// The hook folder of the device cannot be used; `detail` is why.
pub const HOOKS_UNUSABLE: &str = "hooks_unusable";
/// The device does not know the job.
pub const UNKNOWN_JOB: &str = "unknown_job";
/// Another program holds the file; `detail` is why there is no shadow copy of it either.
pub const FILE_IN_USE: &str = "file_in_use";
/// The file or folder could not be read; `detail` is what the system said.
pub const FILE_UNREADABLE: &str = "file_unreadable";
/// The file or folder disappeared while the backup ran.
pub const FILE_GONE: &str = "file_gone";
/// The file changed while it was read; the last version read is in the backup.
pub const FILE_CHANGED: &str = "file_changed";
/// The file is too large for one backup.
pub const FILE_TOO_LARGE: &str = "file_too_large";
/// The file is only in the cloud and is not downloaded.
pub const FILE_IN_CLOUD: &str = "file_in_cloud";
/// The folder changed or went away while it was read; a drive may have been unmounted.
pub const FOLDER_CHANGED: &str = "folder_changed";
/// A link lies on the way that others can change, or something else took the file's place.
pub const LINK_NOT_FOLLOWED: &str = "link_not_followed";
/// The name, or what a link points to, cannot be written to a backup.
pub const NAME_UNUSABLE: &str = "name_unusable";
/// The name is kept for restores; nothing in it is backed up.
pub const NAME_RESERVED: &str = "name_reserved";
/// The path of the job is excluded by the job's own patterns.
pub const PATH_EXCLUDED: &str = "path_excluded";
/// The path of the job is a link; only the link is backed up.
pub const PATH_IS_LINK: &str = "path_is_link";
/// The path of the job holds nothing to back up.
pub const PATH_EMPTY: &str = "path_empty";
/// The files are from another kind of system and cannot go to this place.
pub const OTHER_PLATFORM: &str = "other_platform";
/// The target or the folders to move are no paths of this device.
pub const TARGET_UNUSABLE: &str = "target_unusable";
/// An earlier restore still waits for a file another program holds; `detail` is the file.
pub const RESTORE_WAITS: &str = "restore_waits";
/// The restore ended before the list did; `detail` is why.
pub const ENDED_EARLY: &str = "ended_early";
/// A path the job names is not there.
pub const PATH_MISSING: &str = "path_missing";
/// The drive of the job is not connected: its folders are not in this backup.
pub const DRIVE_MISSING: &str = "drive_missing";
/// A program after an earlier backup has not run successfully; `detail` is its name.
pub const HOOK_AFTER_OWED: &str = "hook_after_owed";
/// The drive is full.
pub const DISK_FULL: &str = "disk_full";
/// The disk of the server is full, so nothing more could be stored there.
pub const SERVER_DISK_FULL: &str = "server_disk_full";
/// A part of the backup on the server is damaged.
pub const BACKUP_DAMAGED: &str = "backup_damaged";
/// The backup does not hold this.
pub const NOT_IN_BACKUP: &str = "not_in_backup";
/// Something else lies where this belongs: a folder, a link or a file.
pub const IN_THE_WAY: &str = "in_the_way";
/// Two entries of the backup would have the same name or place here.
pub const NAME_CLASH: &str = "name_clash";
/// The folders are nested too deeply for this system.
pub const TOO_DEEP: &str = "too_deep";
/// The place belongs to the backup agent, which no restore writes to.
pub const OWN_FOLDER: &str = "own_folder";
/// It could not be written; `detail` is why.
pub const WRITE_FAILED: &str = "write_failed";
/// A link from another kind of system leads nowhere here.
pub const LINK_OTHER_PLATFORM: &str = "link_other_platform";
/// Restored, but its owner, time or attributes could not be set.
pub const ATTRIBUTES_NOT_SET: &str = "attributes_not_set";
/// The owner is not the one it had; `detail` is how many entries.
pub const OWNER_NOT_KEPT: &str = "owner_not_kept";
/// The permission to run as owner or group was left out; `detail` is how many entries.
pub const SPECIAL_LEFT_OUT: &str = "special_left_out";
/// A folder above was missing and was made; check who may open it.
pub const MADE_ABOVE: &str = "made_above";
/// The folder restored into may be opened by everyone who can sign in; `detail` is the folder.
pub const FOLDER_OPEN_TO_ALL: &str = "folder_open_to_all";
/// The folder restored into belongs to another user; `detail` is the folder.
pub const FOLDER_OF_ANOTHER: &str = "folder_of_another";
/// The files are too many, too large or too deeply nested for a trial.
pub const TRIAL_TOO_LARGE: &str = "trial_too_large";
/// The trial could not be made; `detail` is why. It says nothing about the backup.
pub const TRIAL_NOT_POSSIBLE: &str = "trial_not_possible";
/// None of the files drawn for a trial is at the device any more as it was backed up, or the device
/// could not show that it has them; so nothing was tried out. It says nothing about the backup. When
/// it stays that way every file may have been changed, which is what an extortion program does.
pub const TRIAL_UNPROVEN: &str = "trial_unproven";
/// The device took the order for a trial and did not answer.
pub const TRIAL_UNANSWERED: &str = "trial_unanswered";
/// There is not enough free space for a trial.
pub const NO_SPACE_FOR_TRIAL: &str = "no_space_for_trial";
/// The file came back with another size, time or content; `detail` is which.
pub const CAME_BACK_DIFFERENT: &str = "came_back_different";
/// The image cannot be written to the target; `detail` is why.
pub const IMAGE_TARGET: &str = "image_target";
/// What was written is not what the backup holds; `detail` is where.
pub const IMAGE_DIFFERS: &str = "image_differs";
/// The drive of the job was taken away while the backup ran.
pub const DRIVE_REMOVED: &str = "drive_removed";
/// The backups of the computer were paused for longer than a run can wait.
pub const PAUSED: &str = "paused";
/// The backups of the computer need more than its limit, so no new one begins.
pub const QUOTA: &str = "quota";
/// The server ended the run because it went beyond the limit of the computer.
pub const QUOTA_REACHED: &str = "quota_reached";
/// The server ended the run: the device gave signs of life but sent nothing of its files for hours.
pub const STALLED: &str = "stalled";
/// The new agent has no signature of the release key, or it does not fit.
pub const UPDATE_UNSIGNED: &str = "update_unsigned";
/// The new agent could not be fetched or put in place; `detail` is why.
pub const UPDATE_FAILED: &str = "update_failed";
/// The new agent did not start or did not reach the server; the old one is back.
pub const UPDATE_TAKEN_BACK: &str = "update_taken_back";

/// The disk of the job or restore is not there, has no identity, or there are two alike.
pub const DISK_MISSING: &str = "disk_missing";
/// The disk, or something on it, is mounted or otherwise in use.
pub const DISK_IN_USE: &str = "disk_in_use";
/// The disk holds the running system, which is never written over.
pub const DISK_SYSTEM: &str = "disk_system";
/// The agent has no administrator or root rights to open disks.
pub const DISK_NO_RIGHTS: &str = "disk_no_rights";
/// A volume on the disk is locked by BitLocker; `detail` is the drive or partition.
pub const DISK_LOCKED: &str = "disk_locked";
/// The partition table of the disk is damaged; `detail` is how.
pub const DISK_TABLE: &str = "disk_partition_table";
/// The disk cannot be handled; `detail` is why.
pub const DISK_UNSUPPORTED: &str = "disk_unsupported";
/// The disk to write is smaller than the image.
pub const DISK_TOO_SMALL: &str = "disk_too_small";
/// The disk to write has sectors of another size than the disk of the image.
pub const DISK_SECTOR: &str = "disk_sector";
/// Something was written to the disk, or it was taken into use, while it was read.
pub const DISK_CHANGED: &str = "disk_changed";
/// A volume was read while it was in use and may not be consistent; `detail` is the drive.
pub const DISK_VOLUME_LIVE: &str = "disk_volume_live";
/// The disk of this identity has another partition table than it had before: at the last backup,
/// or when the restore that goes on was taken.
pub const DISK_REPLACED: &str = "disk_replaced";

/// Those that say of a warning that a whole path of the job is not in the backup. An empty folder is
/// one of them: a drive that is not mounted looks like it.
pub const WITHOUT_A_PATH: &[&str] = &[
    DRIVE_MISSING,
    DRIVE_MOVED,
    DRIVE_REMOVED,
    PATH_MISSING,
    PATH_EMPTY,
];

pub const REASONS: &[&str] = &[
    SILENT,
    SERVER_STOPPED,
    AGENT_STOPPED,
    HOOK_BEFORE_EXIT,
    HOOK_AFTER_EXIT,
    DRIVE_MOVED,
    CANCELLED,
    SERVER_UNREACHABLE,
    RUN_REJECTED,
    AGENT_FAILED,
    PATTERN_UNUSABLE,
    NOTHING_READABLE,
    ALL_EMPTY,
    IMAGE_UNREADABLE,
    HOOK_BEFORE_FAILED,
    HOOK_AFTER_FAILED,
    HOOKS_UNUSABLE,
    UNKNOWN_JOB,
    FILE_IN_USE,
    FILE_UNREADABLE,
    FILE_GONE,
    FILE_CHANGED,
    FILE_TOO_LARGE,
    FILE_IN_CLOUD,
    FOLDER_CHANGED,
    LINK_NOT_FOLLOWED,
    NAME_UNUSABLE,
    NAME_RESERVED,
    PATH_EXCLUDED,
    PATH_IS_LINK,
    PATH_EMPTY,
    OTHER_PLATFORM,
    TARGET_UNUSABLE,
    RESTORE_WAITS,
    ENDED_EARLY,
    PATH_MISSING,
    DRIVE_MISSING,
    HOOK_AFTER_OWED,
    DISK_FULL,
    SERVER_DISK_FULL,
    BACKUP_DAMAGED,
    NOT_IN_BACKUP,
    IN_THE_WAY,
    NAME_CLASH,
    TOO_DEEP,
    OWN_FOLDER,
    WRITE_FAILED,
    LINK_OTHER_PLATFORM,
    ATTRIBUTES_NOT_SET,
    OWNER_NOT_KEPT,
    SPECIAL_LEFT_OUT,
    MADE_ABOVE,
    FOLDER_OPEN_TO_ALL,
    FOLDER_OF_ANOTHER,
    TRIAL_TOO_LARGE,
    TRIAL_NOT_POSSIBLE,
    NO_SPACE_FOR_TRIAL,
    CAME_BACK_DIFFERENT,
    IMAGE_TARGET,
    IMAGE_DIFFERS,
    DRIVE_REMOVED,
    PAUSED,
    QUOTA,
    QUOTA_REACHED,
    STALLED,
    TRIAL_UNPROVEN,
    TRIAL_UNANSWERED,
    UPDATE_UNSIGNED,
    UPDATE_FAILED,
    UPDATE_TAKEN_BACK,
    DISK_MISSING,
    DISK_IN_USE,
    DISK_SYSTEM,
    DISK_NO_RIGHTS,
    DISK_LOCKED,
    DISK_TABLE,
    DISK_UNSUPPORTED,
    DISK_TOO_SMALL,
    DISK_SECTOR,
    DISK_CHANGED,
    DISK_VOLUME_LIVE,
    DISK_REPLACED,
];

/// Whether a code is about the programs around a backup.
pub fn is_about_hooks(code: &str) -> bool {
    code.starts_with("hook_")
}
