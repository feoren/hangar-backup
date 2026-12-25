// What a reason of the server or of an agent means (`reason.rs` in the protocol crate) and what to do
// about it. The `detail` texts name what comes with it, always after the sentence.

export const en = {
  silent:
    "The computer said nothing for ten minutes, so the backup was ended. Check that it is on and connected to the network.",
  server_stopped: "The server stopped in the middle of the backup. Start the backup again.",
  agent_stopped:
    "The computer or its agent stopped in the middle of the backup. It begins again by itself.",
  hook_before_exit:
    "The script before the backup failed, so there is no backup. Have a look at it on the computer.",
  hook_after_exit:
    "All files are backed up, but the script after the backup failed. Have a look at it on the computer. The computer keeps trying again by itself.",
  drive_moved:
    "The drive has another letter now, so nothing from there was backed up. Give it its old letter back, or change the folders of the job.",
  drive_missing:
    "The drive is not connected, so nothing from there was backed up. Connect it, and it is included in the next backup.",
  cancelled: "The backup was cancelled.",
  server_unreachable:
    "The computer could not reach the server. Check the network and whether the server is running.",
  run_rejected: "The server did not accept the finished backup. Start the backup again.",
  agent_failed:
    "Something went wrong in the agent on the computer. Try again; if it happens once more, restart the computer.",
  pattern_unusable:
    "One of the patterns for what is left out cannot be used. Correct it in the job.",
  all_empty:
    "There is nothing in the chosen folders, so there is no new backup. First check whether the drive is connected. If files are missing, get them back from an earlier backup.",
  nothing_readable:
    "None of the chosen folders could be read completely. Check whether they are still there and may be opened.",
  image_unreadable: "What the image is made of could not be read. Check whether it is still there.",
  hook_before_failed:
    "The script before the backup did not run to its end, so there is no backup. Have a look at it on the computer.",
  hook_after_failed:
    "All files are backed up, but the script after the backup did not run to its end. Have a look at it on the computer. The computer keeps trying again by itself.",
  hooks_unusable:
    "The folder with the scripts cannot be used. Check on the computer who may write into it.",
  unknown_job: "The computer does not know this job yet. Try again in a moment.",
  file_in_use: "Another program is using the file. Close it before the next backup.",
  file_unreadable: "This could not be read. Check the permissions on the computer.",
  file_gone: "This disappeared while the backup ran.",
  file_changed: "The file changed while it was read. The last version read is in the backup.",
  file_too_large: "The file is too large for one backup.",
  file_in_cloud:
    "The file is only in the cloud. Keep it on the computer as well if it should be backed up.",
  folder_changed:
    "The folder changed or went away while it was read. Check whether the drive is still connected.",
  link_not_followed:
    "On the way there is a link that others can change. To be safe, it was not followed.",
  name_unusable:
    "A name or the target of a link cannot be stored in a backup. Rename it on the computer.",
  name_reserved:
    "This name is reserved for restores, so nothing in it is backed up. Rename the folder if it is yours.",
  path_excluded:
    "The job itself leaves this out. Change what is left out, or take the folder out of the job.",
  path_is_link:
    "This is only a link, so only the link is backed up. Choose the folder it leads to.",
  path_empty: "There is nothing in here to back up.",
  other_platform:
    "These files come from another system and cannot go to this place. Choose a folder to restore them into.",
  target_unusable: "The folder is not valid on this computer. Choose another one.",
  restore_waits:
    "An earlier restore is still waiting for a file that another program is using. Close that program.",
  ended_early: "The restore ended before everything was back. Start it again for the rest.",
  disk_full: "The drive is full. Make some room and try again.",
  server_disk_full:
    "The server's disk is full. Make room there, for example by deleting old backups, and back up again.",
  backup_damaged: "This part of the backup is damaged on the server. Take it from another backup.",
  not_in_backup: "This is not in the backup. Have a look at an earlier one.",
  in_the_way:
    "Something else already lies in this place. Move it away, or restore into another folder.",
  name_clash:
    "Two things in the backup would have the same name here. Restore them into different folders.",
  too_deep: "The folders are nested too deeply for this system. Restore into a folder further up.",
  own_folder:
    "This place belongs to the backup program, and nothing is restored there. Choose another folder.",
  write_failed: "This could not be written. Check the permissions and the drive.",
  link_other_platform: "This link comes from another system and leads nowhere here.",
  attributes_not_set: "The file is back, but its owner, time or attributes could not be set.",
  owner_not_kept:
    "The files are back, but they have another owner than before. Check who may open them.",
  special_left_out:
    "The files are back, but without the permission to run as their owner or group. Set it again if a program needs it.",
  made_above: "A folder above was missing and was made. Check who may open it.",
  folder_open_to_all:
    "Everyone who can sign in to this computer may open the folder. Check whether that is all right.",
  folder_of_another: "The folder belongs to another user. Check whether that is all right.",
  trial_too_large: "The files are too many or too large for a trial.",
  trial_not_possible: "The trial could not be made. That says nothing about the backup.",
  trial_unproven:
    "None of the chosen files is still on the computer as it is in the backup, so there was nothing to compare. If this keeps happening although you hardly changed anything, have a look at the files on the computer: ransomware changes them, too.",
  trial_unanswered: "The computer did not answer the trial. Leave it switched on for a while.",
  no_space_for_trial: "There is not enough free space for a trial. Make some room on the computer.",
  came_back_different:
    "The file came back different from what is in the backup. Have the stored data checked in the settings.",
  image_target: "The image cannot be written to this place. Choose another one.",
  image_differs: "What was written is not what the backup holds. Write the image back once more.",
  drive_removed:
    "The drive was taken away while the backup ran, so there is no backup. Connect it again and keep it connected until the end.",
  path_missing:
    "A folder or file of the job is not there: its drive is not connected, or it was deleted or renamed. Have a look at the job.",
  hook_after_owed:
    "The script after an earlier backup has not ended well yet. Have a look at it on the computer. The computer keeps trying again by itself.",
  paused:
    "The computer was paused for too long for this backup to wait. It is made by itself after the pause.",
  quota:
    "The storage limit of this computer is reached, so no new backup begins. Raise it on the page of the computer or delete old backups.",
  quota_reached:
    "The backup went beyond the storage limit of this computer and was ended for that reason. Raise it on the page of the computer or delete old backups.",
  stalled:
    "The computer could be reached but sent no data for hours, so the backup was ended. If another try does not help, restart the computer.",
  update_unsigned:
    "The new version is not proven to come from the maker, so it was not installed. Put the original files of a release on the server.",
  update_failed:
    "The new version could not be fetched or put in place. The computer keeps working with the old one. Try it again.",
  update_taken_back:
    "The new version did not start or did not reach the server, so the old one is back. Backups go on as before.",
  "detail.said": "Message: {detail}",
  "detail.code": "Exit code: {detail}",
  "detail.drive": "It is now: {detail}",
  "detail.count": "Affected: {detail}",
  "detail.file": "File: {detail}",
  "detail.folder": "Folder: {detail}",
  "detail.script": "Script: {detail}",

  // Whole disks
  disk_missing:
    "The disk is not there or cannot be told apart from another. Connect it and try again.",
  disk_in_use: "The disk is in use. Unmount it, close programs that use it and try again.",
  disk_system:
    "The system runs from this disk, so it was not written. Only the rescue stick can do that.",
  disk_no_rights:
    "The program on the computer may not access the disk. Install it there again as a service.",
  disk_locked: "A drive on the disk is locked with BitLocker. Unlock it and try again.",
  disk_partition_table: "The partition table of the disk is damaged and cannot be read.",
  disk_unsupported: "This kind of disk is not supported.",
  disk_too_small:
    "The disk is smaller than the one in the backup. Use one that is at least as large.",
  disk_sector:
    "The disk is built differently from the one in the backup, its sectors have another size. Use another one. The same happens when the backup does not say the sector size.",
  disk_changed:
    "The disk was changed or used in the meantime. Close programs that use it and try again.",
  disk_replaced:
    "The disk has another partition table than before. Check that it is the right one.",
  disk_volume_live:
    "This drive was read while it was in use. Files that were open may be incomplete in it.",
  "detail.volume": "Drive: {detail}",
};
