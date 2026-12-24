#!/bin/sh
# Hangar Backup: empties the export of KIND after the backup.
rm -f -- "$(dirname "$0")/../export/KIND"/*
