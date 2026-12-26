import { useCallback, useEffect, useId, useState, type SubmitEvent } from "react";

import {
  changeLatest,
  createJob,
  fetchDevices,
  fetchJobs,
  NEW_JOB,
  runJob,
  type Answer,
  type Device,
  type Job,
  type JobSettings,
} from "./api";
import {
  draftOf,
  draftOfJob,
  draftOfNew,
  draftsKept,
  forgetDraft,
  readDraft,
  writeDraft,
  type Content,
  type JobDraft,
} from "./draft";
import { DiskField } from "./DiskPicker";
import { diskError, knowsDisks } from "./disks";
import { FolderPicker } from "./FolderPicker";
import { HookFields } from "./HookFields";
import { Icon } from "./Icon";
import { useConfirming } from "./Identify";
import { IMAGE_EXAMPLES, imageError, imageName, isDevicePath, isImagePath } from "./image";
import { isPaused } from "./JobRow";
import { withUsual } from "./leaveOut";
import { LeaveOutGroups } from "./LeaveOutGroups";
import { MeasuredSize } from "./MeasuredSize";
import { shownPath } from "./paths";
import { RetentionPreview } from "./RetentionPreview";
import { Link, navigate } from "./router";
import { OnConnectFields } from "./OnConnect";
import {
  fullOnly,
  MethodFields,
  PlanFields,
  RetentionFields,
  ScheduleText,
  withMethod,
} from "./Schedule";
import {
  excludesFor,
  hoursOf,
  presetOf,
  restingJob,
  suggestedName,
  usualPaths,
  type Suggestions,
} from "./suggestions";
import { SuggestedFolders } from "./SuggestedFolders";
import { text } from "./text";
import { belowDevice, type Crumb } from "./trail";
import { Choice, ErrorText, Field, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { useMeasure } from "./useMeasure";
import { useSuggestions } from "./useSuggestions";

interface NewJobProps {
  deviceId: number;
  /** What it is to back up, when somebody came here for that; empty for a proposal. */
  paths?: string[];
}

/** The other jobs only help to propose folders: without them the form is there all the same. */
async function fetchForNew(): Promise<Answer<{ jobs: Job[]; devices: Device[] }>> {
  const [jobs, devices] = await Promise.all([fetchJobs(), fetchDevices()]);
  if (!devices.ok) return devices;
  return { ok: true, value: { jobs: jobs.ok ? jobs.value : [], devices: devices.value } };
}

export function NewJob({ deviceId, paths = [] }: NewJobProps) {
  const { value, error, reload } = useLoaded(fetchForNew, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const device = value.devices.find((known) => known.id === deviceId);
  if (!device) return <Waiting error="not_found" />;
  return (
    <JobForm
      title={text("job.new")}
      trail={belowDevice(device)}
      device={device}
      settings={NEW_JOB}
      place={draftOfNew(deviceId, paths)}
      isNew
      jobs={value.jobs.filter((job) => job.deviceId === deviceId)}
      wanted={paths}
      back={`/devices/${String(deviceId)}`}
      save={async (settings) => {
        const answer = await createJob(deviceId, settings);
        if (answer.ok) navigate(`/jobs/${String(answer.value.id)}`, "replace");
        return answer;
      }}
    />
  );
}

interface FirstJobProps {
  device: Device;
  /** It is there, and its first backup is ordered. */
  done: () => Promise<void>;
}

/** The first job of the first computer: only what is backed up is asked for, the rest is as most
 * people want it. Its first backup begins right away. */
export function FirstJob({ device, done }: FirstJobProps) {
  return (
    <JobForm
      title={null}
      device={device}
      settings={NEW_JOB}
      place={draftOfNew(device.id)}
      isNew
      back={`/devices/${String(device.id)}`}
      save={async (settings) => {
        const answer = await createJob(device.id, settings);
        if (!answer.ok) return answer;
        // Where this fails, the next step has the button for it.
        await runJob(answer.value.id, "full");
        await done();
        return answer;
      }}
    />
  );
}

interface Editable {
  settings: Job;
  device: Device;
}

export function EditJob({ id }: { id: number }) {
  const load = useCallback(async (): Promise<Answer<Editable>> => {
    const [jobs, devices] = await Promise.all([fetchJobs(), fetchDevices()]);
    if (!jobs.ok) return jobs;
    if (!devices.ok) return devices;
    const settings = jobs.value.find((job) => job.id === id);
    const device = devices.value.find((known) => known.id === settings?.deviceId);
    return settings && device
      ? { ok: true, value: { settings, device } }
      : { ok: false, error: "not_found" };
  }, [id]);
  const { value, error, reload } = useLoaded(load, null);
  const { confirming, question } = useConfirming();
  if (!value) return <Waiting error={error} retry={reload} />;
  const page = `/jobs/${String(id)}`;
  return (
    <>
      <JobForm
        title={text("job.edit")}
        trail={belowDevice(value.device, { id, name: value.settings.name })}
        id={id}
        device={value.device}
        settings={value.settings}
        turnsOn={value.settings.held === "restoring"}
        paused={isPaused(value.settings)}
        place={draftOfJob(id)}
        back={page}
        save={async (settings) => {
          // Whether it is on is not asked here, so it stays as it is by now.
          const answer = await confirming((identity) =>
            changeLatest(id, ({ enabled }) => ({ ...settings, enabled }), identity),
          );
          if (answer?.ok) navigate(page, "replace");
          return answer;
        }}
      />
      {question}
    </>
  );
}

interface JobFormProps {
  /** `null` where the page around it has one: then it is the short form of the first steps. */
  title: string | null;
  /** The way to it, above its title. */
  trail?: Crumb[];
  /** Of a job that exists. */
  id?: number;
  device: Device;
  settings: JobSettings;
  /** Where what was typed is kept until it is saved or thrown away. */
  place: string;
  /** Only then can the method be chosen. */
  isNew?: boolean;
  /** The other ones of the device, for a new one. */
  jobs?: Job[];
  /** The folders a new job starts with; empty for the usual ones that no job has yet. */
  wanted?: string[];
  /** The server turns the job on once the files of a move are there, whatever is saved here. */
  turnsOn?: boolean;
  /** Somebody paused it, on its page. It stays so, whatever is saved here. */
  paused?: boolean;
  back: string;
  /** `null` when somebody was asked for the password and went back instead. */
  save: (settings: JobSettings) => Promise<Answer<unknown> | null>;
}

/** What a form starts with: for a new job the folders that are asked for or proposed. */
function startOf(
  { settings, isNew, jobs = [], wanted = [], device: { online, platform } }: JobFormProps,
  known: Suggestions | null,
): JobDraft {
  if (!isNew) return draftOf(settings, null);
  const isResting = (path: string) => restingJob(path, jobs, platform) !== undefined;
  // A computer that is off may have changed since: nothing is proposed for it.
  const paths = wanted.length > 0 ? wanted : online ? usualPaths(known, isResting) : [];
  const preset = presetOf(settings, paths, known, platform);
  const draft = draftOf(preset, preset.name);
  return { ...draft, excludes: withUsual(draft.excludes, platform) };
}

/** Starts with what was typed before the session ended, if anything, and can throw that away. */
function JobForm(props: JobFormProps) {
  const { place, device } = props;
  const { known, looking } = useSuggestions(device);
  const [restored, setRestored] = useState(() => readDraft(place));
  // A new round starts the fields again from the job as it is.
  const [round, setRound] = useState(0);
  return (
    <JobFields
      key={round}
      {...props}
      known={known}
      looking={looking}
      restored={restored}
      discard={() => {
        forgetDraft(place);
        setRestored(null);
        setRound(round + 1);
      }}
    />
  );
}

interface JobFieldsProps extends JobFormProps {
  /** What the device has, once it is known. */
  known: Suggestions | null;
  looking: boolean;
  restored: JobDraft | null;
  discard: () => void;
}

function JobFields(props: JobFieldsProps) {
  const { title, trail = [], device, settings, place, isNew, turnsOn, paused, back } = props;
  const { save, restored, discard } = props;
  const { known, looking } = props;
  // The name follows the first folder until somebody types one of their own.
  const [start, setStart] = useState(() => startOf(props, known));
  const [used, setUsed] = useState(known);
  const first = fitting(restored, start, isNew === true) ?? start;
  const [name, setName] = useState(first.name);
  const [suggested, setSuggested] = useState(first.suggested);
  const [paths, setPaths] = useState(first.paths);
  const [excludes, setExcludes] = useState(first.excludes);
  const [method, setMethod] = useState(first.method);
  const [schedules, setSchedules] = useState(first.schedules);
  const [retention, setRetention] = useState(first.retention);
  const [content, setContent] = useState(first.content);
  const [image, setImage] = useState(first.image);
  const [disk, setDisk] = useState(first.disk);
  const [hooks, setHooks] = useState(first.hooks);
  const [connect, setConnect] = useState(first.connect);
  const [picking, setPicking] = useState(false);
  const { sending, error, send } = useSending();
  const { platform } = device;
  const brief = title === null;
  const measuring = useMeasure({ device, paths, excludes, eager: isNew === true });

  const current: JobDraft = {
    ...start,
    name,
    suggested,
    method,
    paths,
    excludes,
    content,
    image,
    disk,
    schedules,
    retention,
    hooks,
    connect,
  };
  // As text, since it is a new object every time.
  const typed = JSON.stringify(current);
  const begun = JSON.stringify(start);
  // The device answers while the form is there: what it says is proposed as long as nobody has
  // touched anything.
  if (used !== known) {
    setUsed(known);
    if (isNew && typed === begun) {
      const next = startOf(props, known);
      setStart(next);
      setName(next.name);
      setSuggested(next.suggested);
      setPaths(next.paths);
      setExcludes(next.excludes);
    }
  }

  useEffect(() => {
    writeDraft(place, typed, begun);
  }, [place, typed, begun]);
  // Leaving the form throws the draft away, unless the session ended under it.
  useEffect(
    () => () => {
      if (!draftsKept()) forgetDraft(place);
    },
    [place],
  );

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const patterns = excludes
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    // An image has no folders and nothing left out: whatever was chosen for files stays behind.
    const source = disk
      ? { source: disk.path, disk: disk.id }
      : image === null
        ? null
        : { source: image.trim() };
    const what =
      source === null ? { paths, excludes: patterns } : { paths: [], excludes: [], image: source };
    const every = connect === null ? null : hoursOf(connect.hours);
    const drive =
      isFiles && connect !== null && every !== null
        ? { onConnect: { volume: connect.volume, everyHours: every } }
        : {};
    const scripts = hooks.before === null && hooks.after === null ? {} : { hooks };
    const answer = await send(() =>
      save({
        name: name.trim(),
        enabled: settings.enabled,
        method,
        schedules,
        retention,
        ...what,
        ...scripts,
        ...drive,
      }),
    );
    if (answer?.ok) forgetDraft(place);
  };
  // The name follows the source of an image as it follows the first folder.
  const follow = (next: string) => {
    if (suggested !== null && name === suggested && next !== "") {
      setName(next);
      setSuggested(next);
    }
  };
  const isFiles = content === "files";
  const chooseContent = (next: Content) => {
    if (next === content) return;
    setContent(next);
    setImage(next === "image" ? "" : null);
    setDisk(null);
    // Images know full backups only, and get along with each other's times.
    if (next === "files") setSchedules(withMethod(schedules, method));
    else if (isFiles) setSchedules(fullOnly(schedules));
  };
  // Whole disks: offered, or said why not, as soon as the computer has told what it can do.
  const offersDisks = content === "disk" || (knowsDisks(device) && device.lastSeenAt !== null);
  const offersImage = content === "image" || device.canImage;
  // Only a new job can be anything; a job keeps what it is.
  const canChoose = isNew === true && (offersDisks || offersImage);
  const choose = (picked: string[]) => {
    setPaths(picked);
    setExcludes(excludesFor(excludes, paths, picked, known));
    follow(suggestedName(picked, known, platform));
  };
  // Only for a new job, and while the computer answers: then they are there to be chosen.
  const folders = isNew && device.online ? (known?.folders ?? []) : [];
  const usual = folders.length > 0;
  const own = paths.filter((path) => !folders.some((folder) => folder.path === path));
  const hoursReady = !isFiles || connect === null || hoursOf(connect.hours) !== null;
  const contentReady = {
    files: paths.length > 0,
    disk: disk !== null,
    image: image !== null && sourceProblem(image.trim(), platform) === null,
  }[content];
  const complete =
    contentReady &&
    name.trim() !== "" &&
    hoursReady &&
    schedules.every(({ weekdays }) => weekdays.length > 0);
  const shownError =
    error === "unsupported" && (hooks.before !== null || hooks.after !== null)
      ? ("hooks.unsupported" as const)
      : error === "unsupported" && connect !== null
        ? ("limits.unsupported" as const)
        : error && !isFiles
          ? content === "disk"
            ? diskError(error)
            : imageError(error)
          : null;

  return (
    <>
      {brief ? (
        <p className="muted with-sign">
          <Icon name="computer" />
          {device.name}
        </p>
      ) : (
        <PageTitle title={title} trail={trail} />
      )}
      {restored && (
        <div className="notice banner draft" role="status">
          <p>{text("job.draft.restored")}</p>
          <button type="button" className="quiet" onClick={discard}>
            {text("job.draft.discard")}
          </button>
        </div>
      )}
      <form className="job-form" onSubmit={(event) => void submit(event)}>
        <section className="card step" aria-labelledby={brief ? "start-step" : "step-what"}>
          {!brief && (
            <h2 id="step-what">
              <span className="step-number" aria-hidden="true">
                1
              </span>
              {text(isNew ? "suggest.title" : "job.paths")}
            </h2>
          )}
          {canChoose && !brief && (
            <div className="content-choices" role="radiogroup" aria-labelledby="step-what">
              <Choice
                name="content"
                checked={isFiles}
                choose={() => {
                  chooseContent("files");
                }}
                label={text("job.content.files")}
                hint={text("job.content.files.hint")}
              />
              {offersDisks && (
                <Choice
                  name="content"
                  checked={content === "disk"}
                  disabled={!device.canDisks && content !== "disk"}
                  choose={() => {
                    chooseContent("disk");
                  }}
                  label={text("disk")}
                  hint={text(device.canDisks ? "job.content.disk.hint" : "disk.needs_update")}
                />
              )}
              {offersImage && (
                <Choice
                  name="content"
                  checked={content === "image"}
                  choose={() => {
                    chooseContent("image");
                  }}
                  label={text("image")}
                  hint={text("job.content.image.hint")}
                />
              )}
            </div>
          )}
          {content === "disk" ? (
            <DiskField
              device={device}
              disk={disk}
              fixed={isNew !== true}
              change={(chosen, model) => {
                setDisk(chosen);
                follow(model || imageName(chosen.path));
              }}
            />
          ) : content === "image" ? (
            <SourceField
              value={image ?? ""}
              platform={platform}
              change={(typed) => {
                setImage(typed);
                follow(imageName(typed.trim()));
              }}
            />
          ) : (
            <>
              {usual && (
                <>
                  <p className="muted">{text("suggest.found")}</p>
                  <SuggestedFolders
                    folders={folders}
                    platform={platform}
                    jobs={props.jobs ?? []}
                    paths={paths}
                    change={choose}
                  />
                </>
              )}
              {isNew && !usual && looking && (
                <p className="muted" role="status">
                  {text("suggest.looking")}
                </p>
              )}
              {!(isNew && looking) && !usual && paths.length === 0 && (
                <p className="muted">{text("job.paths.none")}</p>
              )}
              {own.length > 0 && (
                <ul className="paths">
                  {own.map((path) => (
                    <li key={path}>
                      <Icon name="folder" />
                      <code>{shownPath(path, platform)}</code>
                      <button
                        type="button"
                        className="plain"
                        aria-label={text("job.paths.drop", { path: shownPath(path, platform) })}
                        title={text("remove")}
                        onClick={() => {
                          choose(paths.filter((other) => other !== path));
                        }}
                      >
                        {text("remove")}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              <button
                type="button"
                className={paths.length === 0 && !usual ? undefined : "quiet"}
                onClick={() => {
                  setPicking(true);
                }}
              >
                <Icon name="folder" />
                {text(
                  usual
                    ? "suggest.other"
                    : paths.length === 0
                      ? "job.paths.choose"
                      : "job.paths.change",
                )}
              </button>
              <MeasuredSize
                measuring={measuring}
                platform={platform}
                excludes={excludes}
                first={isNew === true}
              />
            </>
          )}
          {brief && (
            <div className="first-plan">
              <h3>{text("schedule")}</h3>
              <ScheduleText job={{ ...settings, schedules }} />
              <p className="muted">
                {text("start.job.more")}{" "}
                <Link to={`/devices/${String(device.id)}/new-job`}>{text("start.job.all")}</Link>
              </p>
            </div>
          )}
        </section>
        {!brief && (
          <>
            <section className="card step" aria-labelledby="step-when">
              <h2 id="step-when">
                <span className="step-number" aria-hidden="true">
                  2
                </span>
                {text("schedule")}
              </h2>
              <PlanFields
                key={isFiles ? "files" : "image"}
                method={method}
                fullOnly={!isFiles}
                schedules={schedules}
                change={setSchedules}
              />
              {isFiles && (
                <OnConnectFields
                  device={device}
                  paths={paths}
                  known={known}
                  connect={connect}
                  change={setConnect}
                />
              )}
              {paused && <p className="notice">{text("job.paused.text")}</p>}
              {turnsOn && <p className="muted">{text("job.turns_on")}</p>}
            </section>
            <section className="card step" aria-labelledby="step-name">
              <h2 id="step-name">
                <span className="step-number" aria-hidden="true">
                  3
                </span>
                {text("job.name.title")}
              </h2>
              <Field
                label={text("name")}
                hint={text("job.name.hint")}
                value={name}
                change={(typed) => {
                  setName(typed);
                  setSuggested(null);
                }}
                maxLength={100}
                autoComplete="off"
                required
              />
            </section>
            <details className="card advanced">
              <summary>
                <span>{text("job.more")}</span>
                <small>{text(isFiles ? "job.more.hint" : "job.more.hint.image")}</small>
              </summary>
              <div className="advanced-parts">
                {isFiles && (
                  <MethodFields
                    method={method}
                    fixed={!isNew}
                    change={(next) => {
                      setMethod(next);
                      setSchedules(
                        schedules.map((old) =>
                          old.kind === "full" ? old : { ...old, kind: next },
                        ),
                      );
                    }}
                  />
                )}
                <div className="retention">
                  <RetentionFields retention={retention} change={setRetention} />
                  <RetentionPreview
                    job={props.id ?? null}
                    retention={retention}
                    schedules={schedules}
                    connects={isFiles && connect !== null}
                  />
                </div>
                {isFiles && (
                  <>
                    <LeaveOutGroups
                      platform={platform}
                      excludes={excludes}
                      change={setExcludes}
                      measured={measuring.fits ? measuring.value : null}
                    />
                    <div className="field">
                      <label htmlFor="excludes">{text("job.excludes")}</label>
                      <textarea
                        id="excludes"
                        rows={4}
                        spellCheck={false}
                        aria-describedby="excludes-hint"
                        value={excludes}
                        onChange={(event) => {
                          setExcludes(event.target.value);
                        }}
                      />
                      <small id="excludes-hint">{text("job.excludes.hint")}</small>
                    </div>
                  </>
                )}
                {(device.canHooks || hooks.before !== null || hooks.after !== null) && (
                  <HookFields
                    deviceId={device.id}
                    platform={platform}
                    paths={paths}
                    add={(path) => {
                      choose([...paths, path]);
                    }}
                    hooks={hooks}
                    change={setHooks}
                  />
                )}
              </div>
            </details>
          </>
        )}
        <div role="alert">
          {shownError ? <p className="error">{text(shownError)}</p> : <ErrorText error={error} />}
        </div>
        <div className="actions form-end">
          {!complete && (
            <small className="missing">
              {text(missing(content, contentReady, name, hoursReady))}
            </small>
          )}
          {!brief && (
            <button
              type="button"
              className="quiet"
              onClick={() => {
                forgetDraft(place);
                navigate(back, "replace");
              }}
            >
              {text("cancel")}
            </button>
          )}
          <button type="submit" disabled={sending || !complete}>
            {text(brief ? "start.job.save" : isNew ? "job.create" : "save")}
          </button>
        </div>
      </form>
      {picking && (
        <FolderPicker
          device={device}
          title={text("job.paths.choose")}
          several
          chosen={paths}
          done={(picked) => {
            choose(picked);
            setPicking(false);
          }}
          close={() => {
            setPicking(false);
          }}
        />
      )}
    </>
  );
}

/** What still keeps the job from being saved, next to the button that waits for it. */
function missing(content: Content, contentReady: boolean, name: string, hoursReady: boolean) {
  if (!contentReady) {
    return (
      {
        files: "job.missing.paths",
        disk: "job.missing.disk",
        image: "job.missing.source",
      } as const
    )[content];
  }
  if (!hoursReady) return "connect.missing" as const;
  return name.trim() === "" ? ("job.missing.name" as const) : ("schedule.no_day" as const);
}

/**
 * A draft that fits the form: one of a job that exists keeps the job's content, files or an image,
 * since that cannot change (409 `content`). `null` when there is none.
 */
function fitting(restored: JobDraft | null, start: JobDraft, isNew: boolean): JobDraft | null {
  if (restored === null || isNew) return restored;
  if (restored.content === start.content) return restored;
  const { content, image, disk, paths, excludes } = start;
  // An image makes full backups only; a job of files can keep any times.
  const schedules = content === "files" ? restored.schedules : fullOnly(restored.schedules);
  return { ...restored, content, image, disk, paths, excludes, schedules };
}

/** What is wrong with a source as typed, or `null` when it can be sent. */
function sourceProblem(typed: string, platform: Device["platform"]) {
  if (isDevicePath(typed)) return "job.source.drive" as const;
  return isImagePath(typed, platform) ? null : ("image.path.wrong" as const);
}

interface SourceFieldProps {
  value: string;
  platform: Device["platform"];
  change: (value: string) => void;
}

/**
 * The file an image is read from, typed as the device writes it. Said to be wrong only
 * once something is typed: an empty field is what is still missing, named beside the button.
 */
function SourceField({ value, platform, change }: SourceFieldProps) {
  const id = useId();
  const typed = value.trim();
  const wrong = typed === "" ? null : sourceProblem(typed, platform);
  return (
    <div className="field">
      <label htmlFor={id}>{text("job.source")}</label>
      <input
        id={id}
        value={value}
        spellCheck={false}
        autoComplete="off"
        autoCapitalize="off"
        aria-invalid={wrong !== null || undefined}
        aria-describedby={wrong !== null ? `${id}-hint ${id}-error` : `${id}-hint`}
        onChange={(event) => {
          change(event.target.value);
        }}
      />
      <small id={`${id}-hint`}>{text("job.source.hint", { file: IMAGE_EXAMPLES[platform] })}</small>
      {wrong !== null && (
        <p id={`${id}-error`} className="error">
          {text(wrong)}
        </p>
      )}
    </div>
  );
}
