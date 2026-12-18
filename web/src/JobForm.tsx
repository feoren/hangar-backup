import { useCallback, useState, type SubmitEvent } from "react";

import {
  changeJob,
  createJob,
  fetchDevices,
  fetchJobs,
  NEW_JOB,
  type Answer,
  type Device,
  type JobSettings,
} from "./api";
import { FolderPicker } from "./FolderPicker";
import { Icon } from "./Icon";
import { lastName, shownPath } from "./paths";
import { navigate } from "./router";
import { MethodFields, PlanFields, RetentionFields } from "./Schedule";
import { text } from "./text";
import { ErrorText, Field, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export function NewJob({ deviceId }: { deviceId: number }) {
  const { value, error, reload } = useLoaded(fetchDevices, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const device = value.find((known) => known.id === deviceId);
  if (!device) return <Waiting error="not_found" />;
  return (
    <JobForm
      title={text("job.new")}
      device={device}
      settings={NEW_JOB}
      isNew
      back={`/devices/${String(deviceId)}`}
      save={async (settings) => {
        const answer = await createJob(deviceId, settings);
        if (answer.ok) navigate(`/jobs/${String(answer.value.id)}`, "replace");
        return answer;
      }}
    />
  );
}

interface Editable {
  settings: JobSettings;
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
  if (!value) return <Waiting error={error} retry={reload} />;
  const page = `/jobs/${String(id)}`;
  return (
    <JobForm
      title={text("job.edit")}
      device={value.device}
      settings={value.settings}
      back={page}
      save={async (settings) => {
        const answer = await changeJob(id, settings);
        if (answer.ok) navigate(page, "replace");
        return answer;
      }}
    />
  );
}

interface JobFormProps {
  title: string;
  device: Device;
  settings: JobSettings;
  /** Only then can the method be chosen. */
  isNew?: boolean;
  back: string;
  save: (settings: JobSettings) => Promise<Answer<unknown>>;
}

function JobForm({ title, device, settings, isNew, back, save }: JobFormProps) {
  const [name, setName] = useState(settings.name);
  // The name follows the first folder until somebody types one of their own.
  const [suggested, setSuggested] = useState<string | null>(isNew ? "" : null);
  const [paths, setPaths] = useState(settings.paths);
  const [excludes, setExcludes] = useState(settings.excludes.join("\n"));
  const [enabled, setEnabled] = useState(settings.enabled);
  const [method, setMethod] = useState(settings.method);
  const [schedules, setSchedules] = useState(settings.schedules);
  const [retention, setRetention] = useState(settings.retention);
  const [picking, setPicking] = useState(false);
  const { sending, error, send } = useSending();
  const { platform } = device;

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const patterns = excludes
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    await send(() =>
      save({
        name: name.trim(),
        enabled,
        method,
        paths,
        excludes: patterns,
        schedules,
        retention,
      }),
    );
  };
  const choose = (picked: string[]) => {
    setPaths(picked);
    setPicking(false);
    const [first] = picked;
    if (suggested !== null && name === suggested && first !== undefined) {
      const next = shownPath(lastName(first), platform);
      setName(next);
      setSuggested(next);
    }
  };
  const complete =
    paths.length > 0 &&
    name.trim() !== "" &&
    schedules.every(({ weekdays }) => weekdays.length > 0);

  return (
    <>
      <PageTitle title={title} />
      <p className="muted subtitle">
        <Icon name="computer" />
        {device.name}
      </p>
      <form className="job-form" onSubmit={(event) => void submit(event)}>
        <section className="card step" aria-labelledby="step-what">
          <h2 id="step-what">
            <span className="step-number" aria-hidden="true">
              1
            </span>
            {text("job.paths")}
          </h2>
          {paths.length === 0 ? (
            <p className="muted">{text("job.paths.none")}</p>
          ) : (
            <ul className="paths">
              {paths.map((path) => (
                <li key={path}>
                  <Icon name="folder" />
                  <code>{shownPath(path, platform)}</code>
                  <button
                    type="button"
                    className="plain"
                    aria-label={text("job.paths.drop", { path: shownPath(path, platform) })}
                    title={text("remove")}
                    onClick={() => {
                      setPaths(paths.filter((other) => other !== path));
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
            className={paths.length === 0 ? undefined : "quiet"}
            onClick={() => {
              setPicking(true);
            }}
          >
            <Icon name="folder" />
            {text(paths.length === 0 ? "job.paths.choose" : "job.paths.change")}
          </button>
        </section>
        <section className="card step" aria-labelledby="step-when">
          <h2 id="step-when">
            <span className="step-number" aria-hidden="true">
              2
            </span>
            {text("schedule")}
          </h2>
          <PlanFields method={method} schedules={schedules} change={setSchedules} />
          {!isNew && schedules.length > 0 && (
            <label className="choice">
              <input
                type="checkbox"
                checked={enabled}
                onChange={(event) => {
                  setEnabled(event.target.checked);
                }}
              />
              {text("schedule.active")}
            </label>
          )}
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
            <small>{text("job.more.hint")}</small>
          </summary>
          <div className="advanced-parts">
            <MethodFields
              method={method}
              fixed={!isNew}
              change={(next) => {
                setMethod(next);
                setSchedules(
                  schedules.map((old) => (old.kind === "full" ? old : { ...old, kind: next })),
                );
              }}
            />
            <RetentionFields retention={retention} change={setRetention} />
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
          </div>
        </details>
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions form-end">
          {!complete && <small className="missing">{text(missing(paths, name))}</small>}
          <button
            type="button"
            className="quiet"
            onClick={() => {
              navigate(back, "replace");
            }}
          >
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || !complete}>
            {text(isNew ? "job.create" : "save")}
          </button>
        </div>
      </form>
      {picking && (
        <FolderPicker
          device={device}
          title={text("job.paths.choose")}
          several
          chosen={paths}
          done={choose}
          close={() => {
            setPicking(false);
          }}
        />
      )}
    </>
  );
}

/** What still keeps the job from being saved, next to the button that waits for it. */
function missing(paths: string[], name: string) {
  if (paths.length === 0) return "job.missing.paths" as const;
  return name.trim() === "" ? ("job.missing.name" as const) : ("schedule.no_day" as const);
}
