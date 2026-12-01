<script setup lang="ts">
import { onMounted, ref } from "vue";
import {
  CheckCircle2,
  KeyRound,
  LoaderCircle,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  XCircle,
} from "@lucide/vue";
import {
  externalConnectorApi,
  externalEnvironmentBadge,
  type ExternalConnectorProfile,
} from "@/lib/external-connector-api";
import { toast } from "@/lib/toast";
import { describeError } from "@/lib/vision-errors";

const profiles = ref<ExternalConnectorProfile[]>([]);
const loading = ref(false);
const saving = ref(false);
const testingId = ref<string | null>(null);
const errorMessage = ref("");

const formOpen = ref(false);
const editingId = ref<string | null>(null);
const formName = ref("");
const formEnv = ref("test");
const formBaseUrl = ref("");
const formToken = ref("");
const formEnabled = ref(true);
const formIsDefault = ref(false);

async function loadProfiles() {
  loading.value = true;
  errorMessage.value = "";
  try {
    profiles.value = await externalConnectorApi.listProfiles();
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    loading.value = false;
  }
}

function openCreateForm() {
  editingId.value = null;
  formName.value = "";
  formEnv.value = "test";
  formBaseUrl.value = "";
  formToken.value = "";
  formEnabled.value = true;
  formIsDefault.value = profiles.value.length === 0;
  formOpen.value = true;
}

function openEditForm(profile: ExternalConnectorProfile) {
  editingId.value = profile.id;
  formName.value = profile.name;
  formEnv.value = profile.environmentLabel;
  formBaseUrl.value = profile.baseUrl;
  formToken.value = "";
  formEnabled.value = profile.enabled;
  formIsDefault.value = profile.isDefault;
  formOpen.value = true;
}

function closeForm() {
  formOpen.value = false;
  editingId.value = null;
  formToken.value = "";
}

async function submitForm() {
  const name = formName.value.trim();
  const baseUrl = formBaseUrl.value.trim();
  const envLabel = formEnv.value.trim() || "custom";
  const token = formToken.value.trim();

  if (!name) {
    toast.error("请输入连接器档案名称");
    return;
  }
  if (!baseUrl) {
    toast.error("请输入服务基础地址（例如 https://example.com/api）");
    return;
  }

  saving.value = true;
  errorMessage.value = "";
  try {
    await externalConnectorApi.upsertProfile({
      id: editingId.value,
      name,
      environmentLabel: envLabel,
      baseUrl,
      token: token ? token : null,
      enabled: formEnabled.value,
      isDefault: formIsDefault.value,
    });
    toast.success(editingId.value ? `已更新连接器「${name}」` : `已添加连接器「${name}」`);
    closeForm();
    await loadProfiles();
  } catch (error) {
    errorMessage.value = describeError(error);
  } finally {
    saving.value = false;
  }
}

async function testProfile(profile: ExternalConnectorProfile) {
  if (testingId.value) return;
  testingId.value = profile.id;
  errorMessage.value = "";
  try {
    const health = await externalConnectorApi.testProfile(profile.id);
    toast.success(
      `连接成功：protocolVersion ${health.protocolVersion}${health.tokenPrefix ? ` · 令牌 ${health.tokenPrefix}…` : ""}`,
    );
    await loadProfiles();
  } catch (error) {
    toast.error(describeError(error));
    await loadProfiles();
  } finally {
    testingId.value = null;
  }
}

async function removeProfile(profile: ExternalConnectorProfile) {
  const confirmed = window.confirm(
    `确定删除连接器档案「${profile.name}」吗？\n\n将同时清除系统凭据库中的访问令牌，以及该环境下的远端作品绑定和推送状态（不会影响本地游戏版本、随记、游玩时长或截图）。`,
  );
  if (!confirmed) return;
  saving.value = true;
  try {
    await externalConnectorApi.deleteProfile(profile.id);
    if (editingId.value === profile.id) closeForm();
    toast.success(`已删除连接器「${profile.name}」`);
    await loadProfiles();
  } catch (error) {
    toast.error(describeError(error));
  } finally {
    saving.value = false;
  }
}

function formatTime(iso: string | null): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString([], {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

onMounted(() => void loadProfiles());
</script>

<template>
  <div class="connector-settings">
    <section class="settings-card connector-card">
      <div class="connector-head">
        <div>
          <span class="eyebrow">可选集成 · protocolVersion 1</span>
          <h2>外部连接器档案</h2>
          <p class="connector-desc">
            Scene Vault 默认完全离线运行；仅在手动点击测试、匹配或推送时才会发起网络请求。可为测试与生产服务分别建立独立档案，实现凭据、绑定与推送快照的严格隔离。
          </p>
        </div>
        <div class="connector-head-actions">
          <button
            type="button"
            class="secondary-action"
            :disabled="loading"
            @click="loadProfiles"
          >
            <RefreshCw :size="15" :class="{ 'animate-spin': loading }" />刷新
          </button>
          <button
            type="button"
            class="primary-action"
            :disabled="saving"
            @click="openCreateForm"
          >
            <Plus :size="15" />新建档案
          </button>
        </div>
      </div>

      <div class="connector-security-note">
        <ShieldCheck :size="15" />
        <span>
          访问令牌（PAT）直接保存在操作系统凭据库中，绝不写入 SQLite 数据库或备份文件；出站推送严格遵守白名单并自动脱敏本地路径与内嵌图片。
        </span>
      </div>

      <div v-if="errorMessage" class="connector-error" role="alert">
        {{ errorMessage }}
      </div>

      <form v-if="formOpen" class="connector-form" @submit.prevent="submitForm">
        <div class="connector-form-title">
          <strong>{{ editingId ? "编辑连接器档案" : "新建连接器档案" }}</strong>
          <button type="button" class="secondary-action" :disabled="saving" @click="closeForm">
            取消
          </button>
        </div>

        <div class="connector-form-grid">
          <label class="connector-field">
            <span>档案名称 <em>*</em></span>
            <input
              v-model="formName"
              type="text"
              placeholder="例如：测试环境 / 生产环境"
              :disabled="saving"
              required
            />
          </label>

          <label class="connector-field">
            <span>环境标签</span>
            <select v-model="formEnv" :disabled="saving">
              <option value="test">test（测试环境）</option>
              <option value="prod">prod（生产环境）</option>
              <option value="staging">staging（预发布）</option>
              <option value="custom">custom（自定义）</option>
            </select>
          </label>
        </div>

        <label class="connector-field">
          <span>服务基础地址（Base URL） <em>*</em></span>
          <input
            v-model="formBaseUrl"
            type="url"
            spellcheck="false"
            placeholder="https://example.com/api"
            :disabled="saving || Boolean(editingId)"
            required
          />
          <small>
            {{
              editingId
                ? "已有档案不可更改地址；如需连接不同环境，请新建独立档案以隔离绑定与待发快照。"
                : "末尾不要带 /integrations/sv/...，客户端会自动拼接协议路径；禁止在地址中包含账号密码。"
            }}
          </small>
        </label>

        <label class="connector-field">
          <span>访问令牌（Bearer PAT）</span>
          <input
            v-model="formToken"
            type="password"
            autocomplete="new-password"
            spellcheck="false"
            :placeholder="editingId ? '留空表示保持当前系统凭据库中的令牌不变' : '输入具有集成作用域的个人访问令牌'"
            :disabled="saving"
          />
          <small>提交后仅保存至系统凭据库，界面永不回显完整明文。</small>
        </label>

        <div class="connector-toggles">
          <label class="connector-check">
            <input v-model="formEnabled" type="checkbox" :disabled="saving" />
            <span>启用此档案</span>
          </label>
          <label class="connector-check">
            <input v-model="formIsDefault" type="checkbox" :disabled="saving" />
            <span>设为默认连接器</span>
          </label>
        </div>

        <div class="connector-form-actions">
          <button type="submit" class="primary-action" :disabled="saving">
            <LoaderCircle v-if="saving" :size="15" class="animate-spin" />
            {{ editingId ? "保存修改" : "创建档案" }}
          </button>
        </div>
      </form>

      <div v-if="loading && !profiles.length" class="connector-empty">
        <LoaderCircle :size="18" class="animate-spin" />正在读取连接器档案…
      </div>

      <div v-else-if="profiles.length" class="profile-list">
        <article
          v-for="profile in profiles"
          :key="profile.id"
          class="profile-row"
          :class="{ disabled: !profile.enabled }"
        >
          <div class="profile-main">
            <div class="profile-title-row">
              <strong>{{ profile.name }}</strong>
              <span
                class="env-pill"
                :data-tone="externalEnvironmentBadge(profile.environmentLabel).tone"
              >
                {{ externalEnvironmentBadge(profile.environmentLabel).text }}
              </span>
              <span v-if="profile.isDefault" class="meta-pill active">默认</span>
              <span v-if="!profile.enabled" class="meta-pill muted">已停用</span>
              <span class="meta-pill" :class="profile.hasSecret ? 'ok' : 'warn'">
                <KeyRound :size="11" />
                {{
                  profile.hasSecret
                    ? profile.tokenPrefix
                      ? `令牌 ${profile.tokenPrefix}…`
                      : "令牌已保存"
                    : "未配置令牌"
                }}
              </span>
            </div>

            <div class="profile-url">{{ profile.baseUrl }}</div>

            <div v-if="profile.lastHealthStatus" class="profile-health" :data-status="profile.lastHealthStatus">
              <CheckCircle2 v-if="profile.lastHealthStatus === 'ok'" :size="13" />
              <XCircle v-else :size="13" />
              <span v-if="profile.lastHealthStatus === 'ok'">
                连通正常 · protocolVersion {{ profile.lastHealthProtocolVersion ?? 1 }}
              </span>
              <span v-else>
                {{ profile.lastHealthMessage || "连接测试失败" }}
              </span>
              <small v-if="profile.lastHealthCheckedAt">
                （{{ formatTime(profile.lastHealthCheckedAt) }}）
              </small>
            </div>
          </div>

          <div class="profile-actions">
            <button
              type="button"
              class="secondary-action"
              :disabled="!profile.enabled || !profile.hasSecret || testingId === profile.id"
              :title="!profile.hasSecret ? '请先编辑并填入访问令牌' : '调用 GET /integrations/sv/health 测试连接'"
              @click="testProfile(profile)"
            >
              <LoaderCircle v-if="testingId === profile.id" :size="14" class="animate-spin" />
              <Plug v-else :size="14" />
              测试连接
            </button>
            <button
              type="button"
              class="secondary-action"
              :disabled="saving"
              @click="openEditForm(profile)"
            >
              <Pencil :size="14" />编辑
            </button>
            <button
              type="button"
              class="secondary-action danger"
              :disabled="saving"
              @click="removeProfile(profile)"
            >
              <Trash2 :size="14" />删除
            </button>
          </div>
        </article>
      </div>

      <div v-else class="connector-empty-box">
        <Plug :size="24" />
        <strong>尚未配置外部连接器</strong>
        <p>如果你只需要本地游玩归档与整理，可以保持此处为空；需要同步游玩快照到外部服务时，点击右上角「新建档案」即可。</p>
      </div>
    </section>
  </div>
</template>

<style scoped>
.connector-settings {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.connector-card {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 20px;
}

.connector-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}

.connector-head h2 {
  margin: 2px 0 6px;
  font-size: 18px;
}

.connector-desc {
  margin: 0;
  max-width: 680px;
  font-size: 12.5px;
  line-height: 1.55;
  color: var(--muted-foreground);
}

.connector-head-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

.connector-security-note {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--ok) 35%, var(--border));
  background: color-mix(in srgb, var(--ok) 7%, var(--background));
  color: var(--foreground);
  font-size: 12px;
  line-height: 1.5;
}

.connector-security-note svg {
  flex: none;
  margin-top: 2px;
  color: var(--ok);
}

.connector-error {
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid color-mix(in srgb, var(--destructive) 45%, var(--border));
  background: color-mix(in srgb, var(--destructive) 10%, var(--card));
  color: var(--destructive);
  font-size: 12.5px;
}

.connector-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 16px;
  border-radius: var(--radius-panel);
  border: 1px solid color-mix(in srgb, var(--primary) 40%, var(--border));
  background: var(--background);
}

.connector-form-title {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 14px;
}

.connector-form-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
}

.connector-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12.5px;
  color: var(--muted-foreground);
}

.connector-field em {
  color: var(--destructive);
  font-style: normal;
}

.connector-field input,
.connector-field select {
  height: 36px;
  padding: 0 10px;
  border-radius: var(--radius-control);
  border: 1px solid var(--input);
  background: var(--card);
  color: var(--foreground);
  font-size: 13px;
}

.connector-field input:disabled {
  opacity: 0.65;
}

.connector-field small {
  font-size: 11.5px;
  color: var(--muted-foreground);
}

.connector-toggles {
  display: flex;
  align-items: center;
  gap: 18px;
  flex-wrap: wrap;
}

.connector-check {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 13px;
  color: var(--foreground);
  cursor: pointer;
}

.connector-form-actions {
  display: flex;
  justify-content: flex-end;
}

.profile-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.profile-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  flex-wrap: wrap;
  padding: 13px 15px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--border);
  background: var(--background);
}

.profile-row.disabled {
  opacity: 0.72;
}

.profile-main {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
  flex: 1 1 280px;
}

.profile-title-row {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
  font-size: 14px;
}

.env-pill,
.meta-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
}

.env-pill[data-tone="prod"] {
  background: color-mix(in srgb, var(--destructive) 16%, transparent);
  color: var(--destructive);
}

.env-pill[data-tone="test"] {
  background: color-mix(in srgb, var(--primary) 16%, transparent);
  color: var(--primary);
}

.env-pill[data-tone="neutral"],
.meta-pill.muted {
  background: var(--muted);
  color: var(--muted-foreground);
}

.meta-pill.active {
  background: color-mix(in srgb, var(--primary) 16%, transparent);
  color: var(--primary);
}

.meta-pill.ok {
  background: color-mix(in srgb, var(--ok) 15%, transparent);
  color: var(--ok);
}

.meta-pill.warn {
  background: color-mix(in srgb, var(--warn) 16%, transparent);
  color: var(--warn);
}

.profile-url {
  font-family: "Cascadia Code", "JetBrains Mono", "Consolas", monospace;
  font-size: 12px;
  color: var(--muted-foreground);
  word-break: break-all;
}

.profile-health {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
  font-size: 12px;
  color: var(--destructive);
}

.profile-health[data-status="ok"] {
  color: var(--ok);
}

.profile-health small {
  color: var(--muted-foreground);
}

.profile-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.secondary-action.danger:hover:not(:disabled) {
  border-color: var(--destructive);
  color: var(--destructive);
}

.connector-empty {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 20px;
  color: var(--muted-foreground);
  font-size: 13px;
}

.connector-empty-box {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 28px 20px;
  border-radius: var(--radius-panel);
  border: 1px dashed var(--border);
  text-align: center;
  color: var(--muted-foreground);
}

.connector-empty-box strong {
  color: var(--foreground);
  font-size: 14px;
}

.connector-empty-box p {
  margin: 0;
  max-width: 480px;
  font-size: 12.5px;
  line-height: 1.5;
}

@media (max-width: 720px) {
  .connector-form-grid {
    grid-template-columns: 1fr;
  }
}
</style>
