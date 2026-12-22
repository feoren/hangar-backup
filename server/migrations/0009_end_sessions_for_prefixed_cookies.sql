-- Over HTTPS the session's cookie is now `__Host-hangar_backup_session`. Cookies do not tell ports
-- apart, so a session cookie from before may have reached other services on the same host; those
-- tokens would stay valid for up to 30 days. Ending every session makes them worthless: the admin
-- signs in once more after the update.
DELETE FROM sessions;
