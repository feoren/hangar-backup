import { useId } from "react";

import type { Job, Platform } from "./api";
import { isBelow, plain, shownPath } from "./paths";
import { FOLDER_KINDS, restingJob, restingText, type KnownFolder } from "./suggestions";
import { text } from "./text";
import { Toggle } from "./ui";

interface SuggestedFoldersProps {
  folders: KnownFolder[];
  platform: Platform;
  /** Those of the device. */
  jobs: Job[];
  /** What the job backs up so far, also of one's own choice. */
  paths: string[];
  change: (paths: string[]) => void;
}

/** The usual folders the computer has, each with a box, those of each person together. */
export function SuggestedFolders(props: SuggestedFoldersProps) {
  const users = [...new Set(props.folders.map(({ user }) => user))];
  return users.map((user) => (
    <OnePerson
      key={user}
      {...props}
      folders={props.folders.filter((folder) => folder.user === user)}
      user={users.length > 1 ? user : null}
    />
  ));
}

interface OnePersonProps extends SuggestedFoldersProps {
  /** `null` when there is only one. */
  user: string | null;
}

function OnePerson({ folders, platform, jobs, paths, change, user }: OnePersonProps) {
  const id = useId();
  const sorted = [...folders].sort(
    (one, other) => FOLDER_KINDS.indexOf(one.kind) - FOLDER_KINDS.indexOf(other.kind),
  );
  return (
    <div className="suggested" role="group" aria-labelledby={user === null ? "step-what" : id}>
      {user !== null && <h3 id={id}>{plain(user)}</h3>}
      <div className="content-choices">
        {sorted.map(({ path, kind, covered, exclude }) => {
          const above = paths.some((other) => isBelow(path, other));
          const resting = covered ? undefined : restingJob(path, jobs, platform);
          const place = shownPath(path, platform);
          const taken = covered ? text("suggest.covered") : resting && restingText(resting);
          return (
            <Toggle
              key={path}
              label={text(`place.${kind}`)}
              hint={
                <>
                  {taken === undefined ? place : `${taken}: ${place}`}
                  {/* The computer says which part of it nobody needs back. */}
                  {exclude.length > 0 && <span className="without">{text("suggest.without")}</span>}
                </>
              }
              checked={above || paths.includes(path)}
              // It comes along with the folder it lies in.
              disabled={above}
              change={(on) => {
                change(
                  on
                    ? [...paths.filter((other) => !isBelow(other, path)), path]
                    : paths.filter((other) => other !== path),
                );
              }}
            />
          );
        })}
      </div>
    </div>
  );
}
