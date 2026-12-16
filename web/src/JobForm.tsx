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
import { shownPath } from "./paths";
import { navigate } from "./router";
import { MethodFields, RetentionFields, ScheduleFields } from "./Schedule";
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
  const [paths, setPaths] = useState(settings.paths);
  const [excludes, setExcludes] = useState(settings.excludes.join("\n"));
  const [enabled, setEnabled] = useState(settings.enabled);
  const [method, setMethod] = useState(settings.method);
  const [schedules, setSchedules] = useState(settings.schedules);
  const [retention, setRetention] = useState(settings.retention);
  const [picking, setPicking] = useState(false);
  const { sending, error, send } = useSending();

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
  const complete =
    paths.length > 0 &&
    name.trim() !== "" &&
    schedules.every(({ weekdays }) => weekdays.length > 0);

  return (
    <>
      <PageTitle title={title} />
      <p className="muted">{device.name}</p>
      <form className="job-form" onSubmit={(event) => void submit(event)}>
        <div className="card form-part">
          <Field
            label={text("name")}
            hint={text("job.name.hint")}
            value={name}
            change={setName}
            maxLength={100}
            required
          />
          <fieldset>
            <legend>{text("job.paths")}</legend>
            <ul className="paths">
              {paths.map((path) => (
                <li key={path}>
                  <code>{shownPath(path, device.platform)}</code>
                  <button
                    type="button"
                    className="quiet"
                    aria-label={text("job.paths.drop", { path: shownPath(path, device.platform) })}
                    onClick={() => {
                      setPaths(paths.filter((other) => other !== path));
                    }}
                  >
                    {text("remove")}
                  </button>
                </li>
              ))}
            </ul>
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setPicking(true);
              }}
            >
              {text("job.paths.choose")}
            </button>
          </fieldset>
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
          <RetentionFields retention={retention} change={setRetention} />
        </div>
        <div className="card form-part">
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
          <ScheduleFields
            method={method}
            schedules={schedules}
            enabled={enabled}
            change={setSchedules}
            enable={setEnabled}
          />
        </div>
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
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
            {text("save")}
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
            setPaths(picked);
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
