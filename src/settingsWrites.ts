import type { SettingsPatch, SettingsUpdate } from "./model";

export class SettingsWrites {
  private pending: SettingsUpdate[] = [];
  private active?: SettingsUpdate;
  private running?: Promise<void>;
  private failed = false;
  private timer?: ReturnType<typeof setTimeout>;
  private save: (update: SettingsUpdate) => Promise<void>;
  private preview: (patch: SettingsPatch) => void;
  private onError: (error: unknown) => void;

  constructor(
    save: (update: SettingsUpdate) => Promise<void>,
    preview: (patch: SettingsPatch) => void,
    onError: (error: unknown) => void,
  ) {
    this.save = save;
    this.preview = preview;
    this.onError = onError;
  }

  private publish() {
    const patch: SettingsPatch = {};
    for (const update of [this.active, ...this.pending]) {
      if (update?.kind === "patch") Object.assign(patch, update.patch);
    }
    this.preview(patch);
  }

  update(update: SettingsUpdate, debounce = false) {
    const last = this.pending.at(-1);
    if (update.kind === "reset") this.pending = [update];
    else if (last?.kind === "patch") Object.assign(last.patch, update.patch);
    else this.pending.push(update);
    this.publish();
    clearTimeout(this.timer);
    const start = () => { void this.flush().catch(this.onError); };
    if (debounce) this.timer = setTimeout(start, 100);
    else start();
  }

  async prepareImport() {
    clearTimeout(this.timer);
    if (!this.failed) {
      try {
        await this.flush();
        return;
      } catch (error) {
        this.onError(error);
      }
    }
    // A retained retry must neither block restore nor replay over the restored snapshot.
    this.pending = [];
    this.failed = false;
    this.publish();
  }

  flush(): Promise<void> {
    clearTimeout(this.timer);
    this.failed = false;
    return this.running ??= Promise.resolve().then(async () => {
      try {
        while ((this.active = this.pending.shift())) {
          await this.save(this.active);
          this.active = undefined;
          this.publish();
        }
      } catch (error) {
        this.failed = true;
        // Retain the failed edit for retry, giving newer edits to the same field precedence.
        const next = this.pending[0];
        if (next?.kind !== "reset" && this.active) {
          if (next?.kind === "patch" && this.active.kind === "patch")
            next.patch = { ...this.active.patch, ...next.patch };
          else this.pending.unshift(this.active);
        }
        throw error;
      } finally {
        this.running = undefined;
        this.active = undefined;
        this.publish();
      }
    });
  }
}
