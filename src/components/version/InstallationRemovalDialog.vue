<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  AlertTriangle,
  CheckCircle2,
  LoaderCircle,
  ShieldAlert,
  ShieldCheck,
} from "@lucide/vue";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { captureStatusLabel, pathFileName } from "@/lib/capture-api";
import {
  versionApi,
  type InstallationRemovalPreflight,
  type ProjectVersionInstallationView,
  type RemoveInstallationResult,
} from "@/lib/version-api";
import { describeError } from "@/lib/vision-errors";

const props = defineProps<{
  open: boolean;
  projectId: string;
  target: ProjectVersionInstallationView | null;
}>();

const emit = defineEmits<{
  (event: "update:open", open: boolean): void;
  (event: "removed", result: RemoveInstallationResult): void;
}>();

const loading = ref(false);
const removing = ref(false);
const errorMessage = ref("");
const preflight = ref<InstallationRemovalPreflight | null>(null);
const uninstallBridge = ref(true);
const removeCaptureSource = ref(true);
const confirmForce = ref(false);

const hardBlocked = computed(
  () =>
    !preflight.value ||
    preflight.value.archiveDestinationNested ||
    preflight.value.inProgressCaptureItems.length > 0,
);

const canSubmit = computed(() => {
  if (!preflight.value || hardBlocked.value || removing.value) return false;
  return preflight.value.canRemoveSafely || confirmForce.value;
});

async function runPreflight() {
  if (!props.target) return;
  loading.value = true;
  errorMessage.value = "";
  preflight.value = null;
  confirmForce.value = false;
  uninstallBridge.value = Boolean(props.target.installation.engineIntegrationId);
  removeCaptureSource.value = true;
  try {
    preflight.value = await versionApi.preflightRemoveInstallation(
      props.projectId,
      props.target.installation.id,
    );
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    loading.value = false;
  }
}

watch(
  () => [props.open, props.target?.installation.id] as const,
  ([open, id]) => {
    if (open && id) {
      void runPreflight();
    }
  },
  { immediate: true },
);

async function executeRemoval() {
  if (!props.target || !preflight.value || !canSubmit.value) return;
  removing.value = true;
  errorMessage.value = "";
  try {
    const result = await versionApi.removeInstallation({
      projectId: props.projectId,
      installationId: props.target.installation.id,
      force: !preflight.value.canRemoveSafely && confirmForce.value,
      uninstallBridge: Boolean(props.target.installation.engineIntegrationId) && uninstallBridge.value,
      removeCaptureSource: removeCaptureSource.value,
    });
    emit("removed", result);
    emit("update:open", false);
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    removing.value = false;
  }
}
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="sv-removal-dialog">
      <DialogTitle>移除关联 / 删包前安全预检</DialogTitle>
      <DialogDescription>
        <strong>不会删除你硬盘上的游戏文件夹。</strong>此处仅在删旧包前检查截图与归档安全，并在确认后解除 Scene Vault 关联、卸载 Bridge 插件及停用对应截图来源监听；所有版本历史与已归档截图均完整保留。
      </DialogDescription>

      <div v-if="target" class="sv-removal-path" :title="target.installation.installDirectory">
        <strong>{{ target.installation.directoryName }}</strong>
        <span>{{ target.installation.installDirectory }}</span>
      </div>

      <div v-if="loading" class="sv-removal-loading">
        <LoaderCircle :size="18" class="animate-spin" />
        <span>正在核对未登记截图、未归档条目与归档目录安全性…</span>
      </div>

      <div v-else-if="errorMessage" class="sv-removal-alert danger" role="alert">
        <ShieldAlert :size="18" />
        <div>
          <strong>预检或移除失败</strong>
          <p>{{ errorMessage }}</p>
        </div>
      </div>

      <template v-else-if="preflight">
        <div
          class="sv-removal-alert"
          :class="preflight.canRemoveSafely ? 'ok' : hardBlocked ? 'danger' : 'warn'"
        >
          <ShieldCheck v-if="preflight.canRemoveSafely" :size="18" />
          <ShieldAlert v-else-if="hardBlocked" :size="18" />
          <AlertTriangle v-else :size="18" />
          <div>
            <strong>
              {{
                preflight.canRemoveSafely
                  ? "检查通过：可安全移除安装记录并清理旧版游戏目录"
                  : hardBlocked
                    ? "存在高危阻塞项，禁止移除此安装"
                    : "发现尚未处理或未归档的截图，建议先完成处理"
              }}
            </strong>
            <ul v-if="preflight.blockingReasons.length" class="sv-reason-list">
              <li v-for="reason in preflight.blockingReasons" :key="reason">{{ reason }}</li>
            </ul>
            <ul v-if="preflight.warnings.length" class="sv-reason-list muted">
              <li v-for="warning in preflight.warnings" :key="warning">{{ warning }}</li>
            </ul>
          </div>
        </div>

        <div class="sv-removal-metrics">
          <span>
            <CheckCircle2 :size="14" />
            已安全归档：<strong>{{ preflight.archivedCaptureCount }}</strong> 张（移除后完整保留）
          </span>
        </div>

        <div v-if="preflight.inProgressCaptureItems.length" class="sv-blocking-box">
          <h4>进行中的任务（{{ preflight.inProgressCaptureItems.length }}）</h4>
          <ul>
            <li v-for="item in preflight.inProgressCaptureItems.slice(0, 12)" :key="item.id">
              <span>{{ pathFileName(item.sourcePath) }}</span>
              <small>{{ captureStatusLabel(item.status as never) }}</small>
            </li>
          </ul>
        </div>

        <div v-if="preflight.unarchivedCaptureItems.length" class="sv-blocking-box">
          <h4>尚未安全归档的截图（{{ preflight.unarchivedCaptureItems.length }}）</h4>
          <ul>
            <li v-for="item in preflight.unarchivedCaptureItems.slice(0, 12)" :key="item.id">
              <span>{{ pathFileName(item.sourcePath) }}</span>
              <small>{{ captureStatusLabel(item.status as never) }}</small>
            </li>
          </ul>
          <p v-if="preflight.unarchivedCaptureItems.length > 12" class="sv-more-hint">
            其余 {{ preflight.unarchivedCaptureItems.length - 12 }} 张未展开，请前往「截图」或「捕获」页完成归档。
          </p>
        </div>

        <div v-if="preflight.unregisteredScreenshotCount > 0" class="sv-blocking-box">
          <h4>目录内未登记截图（{{ preflight.unregisteredScreenshotCount }}）</h4>
          <ul>
            <li v-for="sample in preflight.unregisteredScreenshotSamples.slice(0, 10)" :key="sample">
              <span :title="sample">{{ pathFileName(sample) }}</span>
            </li>
          </ul>
          <p v-if="preflight.unregisteredScreenshotCount > 10" class="sv-more-hint">
            共检测到 {{ preflight.unregisteredScreenshotCount }} 张未入库图片，建议先在「捕获」页导入检查。
          </p>
        </div>

        <label v-if="target?.installation.engineIntegrationId" class="sv-removal-check">
          <input v-model="uninstallBridge" type="checkbox" :disabled="removing" />
          <span>同时安全卸载该目录的 Ren'Py Bridge 插件（仅删清单校验文件）</span>
        </label>

        <label class="sv-removal-check">
          <input v-model="removeCaptureSource" type="checkbox" :disabled="removing" />
          <span>同时从捕获页「截图来源」撤出该目录的监听（不删本机文件）</span>
        </label>

        <label
          v-if="!preflight.canRemoveSafely && !hardBlocked"
          class="sv-removal-check warn-check"
        >
          <input v-model="confirmForce" type="checkbox" :disabled="removing" />
          <span>我已确认跳过上述提醒，仍仅移除安装记录（不删本机目录）</span>
        </label>
      </template>

      <div class="sv-dialog-actions">
        <button
          type="button"
          class="secondary-action"
          :disabled="removing"
          @click="emit('update:open', false)"
        >
          关闭
        </button>
        <button
          v-if="preflight"
          type="button"
          class="secondary-action"
          :disabled="loading || removing"
          @click="runPreflight"
        >
          重新检查
        </button>
        <button
          type="button"
          class="primary-action"
          :disabled="!canSubmit"
          @click="executeRemoval"
        >
          <LoaderCircle v-if="removing" :size="15" class="animate-spin" />
          确认移除安装记录
        </button>
      </div>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
.sv-removal-dialog {
  max-width: 600px;
}

.sv-removal-path {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin-top: 10px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  background: var(--muted);
  font-size: 13px;
}

.sv-removal-path span {
  font-size: 12px;
  color: var(--muted-foreground);
  word-break: break-all;
}

.sv-removal-loading {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 20px 8px;
  color: var(--muted-foreground);
  font-size: 13px;
}

.sv-removal-alert {
  display: flex;
  gap: 10px;
  margin-top: 12px;
  padding: 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  font-size: 13px;
}

.sv-removal-alert.ok {
  border-color: color-mix(in srgb, var(--ok) 45%, var(--border));
  background: color-mix(in srgb, var(--ok) 10%, var(--card));
  color: var(--ok);
}

.sv-removal-alert.warn {
  border-color: color-mix(in srgb, var(--warn) 45%, var(--border));
  background: color-mix(in srgb, var(--warn) 10%, var(--card));
  color: var(--warn);
}

.sv-removal-alert.danger {
  border-color: color-mix(in srgb, var(--destructive) 45%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
}

.sv-reason-list {
  margin: 6px 0 0;
  padding-left: 18px;
  color: var(--foreground);
}

.sv-reason-list.muted {
  color: var(--muted-foreground);
}

.sv-removal-metrics {
  margin-top: 10px;
  font-size: 13px;
  color: var(--muted-foreground);
}

.sv-removal-metrics span {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.sv-blocking-box {
  margin-top: 10px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  background: var(--background);
  font-size: 12px;
}

.sv-blocking-box h4 {
  margin: 0 0 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--foreground);
}

.sv-blocking-box ul {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 130px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.sv-blocking-box li {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  color: var(--foreground);
}

.sv-blocking-box small {
  color: var(--muted-foreground);
}

.sv-more-hint {
  margin: 6px 0 0;
  color: var(--muted-foreground);
}

.sv-removal-check {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 12px;
  font-size: 13px;
  color: var(--foreground);
  cursor: pointer;
}

.sv-removal-check.warn-check {
  color: var(--warn);
}

.sv-dialog-actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
  margin-top: 16px;
}
</style>
