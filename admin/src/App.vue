<script setup lang="ts">
import { onMounted, reactive, ref } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";

interface User {
  id: string;
  username: string;
  role: "admin" | "user";
  status: "active" | "archived";
  created_at: string;
  archived_at?: string;
}
interface PathConfig {
  config_id: string;
  display_name: string;
  save_type: string;
  status: string;
}
interface Conflict {
  id: string;
  path_config_id: string;
  save_type: string;
  local_hash: string;
  remote_hash: string;
  created_at: string;
  resolved_at?: string;
}
interface ReferenceEntry {
  id: number;
  entry_id: string;
  platform: "win" | "linux" | "android";
  reference_path: string;
  hint_text: string;
  operation: "append" | "override";
  enabled: boolean;
  updated_at: string;
}

const loggedIn = ref(false);
const loading = ref(false);
const activeTab = ref("users");
const loginForm = reactive({ username: "", password: "" });
const stats = ref<Record<string, number>>({});
const systemStatus = ref<Record<string, number>>({});
const lostFound = ref<Array<{ id: string; user_id: string; generated_at: string; status: string }>>([]);
const users = ref<User[]>([]);
const conflicts = ref<Conflict[]>([]);
const conflictUserID = ref("");
const references = ref<ReferenceEntry[]>([]);
const newUser = reactive({ username: "", password: "", role: "user" });
const referenceForm = reactive<ReferenceEntry>({
  id: 0,
  entry_id: "",
  platform: "win",
  reference_path: "",
  hint_text: "",
  operation: "append",
  enabled: true,
  updated_at: "",
});
const restoreDialog = ref(false);
const restoreUser = ref<User | null>(null);
const restoreConfigs = ref<PathConfig[]>([]);
const selectedConfigs = ref<string[]>([]);
const editDialog = ref(false);
const editUser = ref<User | null>(null);
const editForm = reactive({ username: "", role: "user" as "user" | "admin" });
const configsDialog = ref(false);
const configsUser = ref<User | null>(null);
const userConfigs = ref<PathConfig[]>([]);

async function api<T>(path: string, options: RequestInit = {}): Promise<T> {
  const response = await fetch(path, {
    ...options,
    credentials: "same-origin",
    headers: {
      ...(options.body ? { "Content-Type": "application/json" } : {}),
      ...(options.headers || {}),
    },
  });
  if (response.status === 401) {
    loggedIn.value = false;
    throw new Error("需要管理员登录");
  }
  const text = await response.text();
  let body: unknown = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = text;
  }
  if (!response.ok) {
    const message =
      body && typeof body === "object" && "error" in body
        ? String((body as { error: unknown }).error)
        : text || `HTTP ${response.status}`;
    throw new Error(message);
  }
  return body as T;
}

async function login() {
  loading.value = true;
  try {
    await api("/api/v1/admin/login", {
      method: "POST",
      body: JSON.stringify(loginForm),
    });
    loggedIn.value = true;
    await refreshAll();
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  } finally {
    loading.value = false;
  }
}

async function logout() {
  await api("/api/v1/admin/logout", { method: "POST" }).catch(() => undefined);
  loggedIn.value = false;
}

async function refreshAll() {
  const [me, nextStats, nextUsers] = await Promise.all([
    api<{ user: User }>("/api/v1/admin/me"),
    api<Record<string, number>>("/api/v1/admin/stats"),
    api<User[]>("/api/v1/admin/users"),
  ]);
  loggedIn.value = true;
  stats.value = nextStats;
  users.value = nextUsers;
  systemStatus.value = await api<Record<string, number>>("/api/v1/admin/status");
  lostFound.value = await api<Array<{ id: string; user_id: string; generated_at: string; status: string }>>(
    "/api/v1/admin/lost-found"
  );
  if (me.user.role !== "admin") {
    loggedIn.value = false;
  }
}

async function expireArchives() {
  try {
    await api("/api/v1/admin/lost-found/expire", { method: "POST" });
    await refreshAll();
    ElMessage.success("已生成 Lost & found 清单");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function reclaimUser(item: { user_id: string }) {
  try {
    await ElMessageBox.confirm(`回收用户 ${item.user_id} 的全部数据？此操作不可撤销。`, "回收归档", {
      type: "error",
    });
    await api(`/api/v1/admin/users/${item.user_id}/reclaim`, { method: "POST" });
    await refreshAll();
  } catch (error) {
    if (error instanceof Error) ElMessage.error(error.message);
  }
}

async function createUser() {
  if (!newUser.username || !newUser.password) {
    ElMessage.warning("用户名和密码必填");
    return;
  }
  try {
    await api("/api/v1/admin/users", {
      method: "POST",
      body: JSON.stringify(newUser),
    });
    newUser.username = "";
    newUser.password = "";
    newUser.role = "user";
    await refreshAll();
    ElMessage.success("用户已创建");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

function openEdit(user: User) {
  editUser.value = user;
  editForm.username = user.username;
  editForm.role = user.role;
  editDialog.value = true;
}

async function saveEdit() {
  if (!editUser.value) return;
  try {
    await api(`/api/v1/admin/users/${editUser.value.id}`, {
      method: "PUT",
      body: JSON.stringify(editForm),
    });
    editDialog.value = false;
    await refreshAll();
    ElMessage.success("用户信息已更新");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function viewConfigs(user: User) {
  configsUser.value = user;
  userConfigs.value = await api<PathConfig[]>(`/api/v1/admin/users/${user.id}/path-configs`);
  configsDialog.value = true;
}

async function archiveUser(user: User) {
  try {
    await ElMessageBox.confirm(`归档用户 ${user.username}？30 天内可以恢复。`, "归档用户", {
      type: "warning",
    });
    await api(`/api/v1/admin/users/${user.id}/archive`, { method: "POST" });
    await refreshAll();
    ElMessage.success("用户已归档");
  } catch (error) {
    if (error instanceof Error) ElMessage.error(error.message);
  }
}

async function openRestore(user: User) {
  restoreUser.value = user;
  selectedConfigs.value = [];
  restoreDialog.value = true;
  restoreConfigs.value = await api<PathConfig[]>(`/api/v1/admin/users/${user.id}/path-configs`);
}

async function restoreSelected() {
  if (!restoreUser.value) return;
  try {
    await api(`/api/v1/admin/users/${restoreUser.value.id}/restore`, {
      method: "POST",
      body: JSON.stringify({ path_config_ids: selectedConfigs.value }),
    });
    restoreDialog.value = false;
    await refreshAll();
    ElMessage.success("用户已恢复；旧设备令牌已失效");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function resetPassword(user: User) {
  const result = await ElMessageBox.prompt("输入新密码（至少 8 位）", `重置 ${user.username} 密码`, {
    inputType: "password",
    inputValidator: (value) => (value && value.length >= 8 ? true : "至少 8 位"),
  }).catch(() => null);
  if (!result) return;
  try {
    await api(`/api/v1/admin/users/${user.id}/reset-password`, {
      method: "POST",
      body: JSON.stringify({ password: result.value }),
    });
    ElMessage.success("密码已重置，旧设备令牌已撤销");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function loadConflicts() {
  if (!conflictUserID.value.trim()) {
    ElMessage.warning("请输入用户 ID");
    return;
  }
  try {
    conflicts.value = await api<Conflict[]>(
      `/api/v1/admin/conflicts?user_id=${encodeURIComponent(conflictUserID.value.trim())}`
    );
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function resolveConflict(conflict: Conflict) {
  try {
    await api(
      `/api/v1/admin/conflicts/${conflict.id}/resolve?user_id=${encodeURIComponent(conflictUserID.value.trim())}`,
      { method: "POST", body: JSON.stringify({ resolution: "resolved-by-admin" }) }
    );
    await loadConflicts();
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function loadReferences() {
  try {
    references.value = await api<ReferenceEntry[]>("/api/v1/admin/reference-entries");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

function editReference(entry: ReferenceEntry) {
  Object.assign(referenceForm, entry);
}

function clearReference() {
  Object.assign(referenceForm, {
    id: 0,
    entry_id: "",
    platform: "win",
    reference_path: "",
    hint_text: "",
    operation: "append",
    enabled: true,
    updated_at: "",
  });
}

async function saveReference() {
  try {
    const route = referenceForm.id
      ? `/api/v1/admin/reference-entries/${referenceForm.id}`
      : "/api/v1/admin/reference-entries";
    await api(route, {
      method: referenceForm.id ? "PUT" : "POST",
      body: JSON.stringify(referenceForm),
    });
    clearReference();
    await loadReferences();
    ElMessage.success("参考条目已保存；它不会自动写入任何 PathConfig");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : String(error));
  }
}

async function deleteReference(entry: ReferenceEntry) {
  try {
    await ElMessageBox.confirm(`删除参考条目 ${entry.entry_id}？`, "删除参考条目", { type: "warning" });
    await api(`/api/v1/admin/reference-entries/${entry.id}`, { method: "DELETE" });
    await loadReferences();
  } catch (error) {
    if (error instanceof Error) ElMessage.error(error.message);
  }
}

onMounted(async () => {
  try {
    await refreshAll();
  } catch {
    loggedIn.value = false;
  }
});
</script>

<template>
  <div v-if="!loggedIn" class="login-page">
    <el-card class="login-card">
      <template #header><h2>SaveSync 管理端</h2></template>
      <el-form label-position="top" @submit.prevent="login">
        <el-form-item label="管理员用户名">
          <el-input v-model="loginForm.username" autocomplete="username" />
        </el-form-item>
        <el-form-item label="密码">
          <el-input v-model="loginForm.password" type="password" show-password autocomplete="current-password" />
        </el-form-item>
        <el-button type="primary" :loading="loading" @click="login">登录</el-button>
      </el-form>
    </el-card>
  </div>

  <div v-else class="admin-page">
    <header class="admin-header">
      <div>
        <h1>SaveSync 管理端</h1>
        <div class="muted">≤50 人自托管 · 管理员 Session Cookie</div>
      </div>
      <el-button @click="logout">退出登录</el-button>
    </header>

    <div class="stats">
      <el-card v-for="(value, key) in stats" :key="key">
        <div class="stat-label">{{ key }}</div>
        <div class="stat-value">{{ value }}</div>
      </el-card>
    </div>

    <el-tabs v-model="activeTab">
      <el-tab-pane label="用户" name="users">
        <el-card>
          <div class="toolbar">
            <el-input v-model="newUser.username" placeholder="用户名" style="width: 180px" />
            <el-input v-model="newUser.password" placeholder="初始密码" type="password" show-password style="width: 180px" />
            <el-select v-model="newUser.role" style="width: 110px">
              <el-option label="用户" value="user" />
              <el-option label="管理员" value="admin" />
            </el-select>
            <el-button type="primary" @click="createUser">创建用户</el-button>
            <el-button @click="refreshAll">刷新</el-button>
          </div>
          <el-table :data="users" stripe>
            <el-table-column prop="username" label="用户名" />
            <el-table-column prop="role" label="角色" width="100" />
            <el-table-column prop="status" label="状态" width="100" />
            <el-table-column prop="created_at" label="创建时间" min-width="190" />
            <el-table-column label="操作" width="430">
              <template #default="{ row }">
                <el-button size="small" @click="openEdit(row)">编辑</el-button>
                <el-button size="small" @click="viewConfigs(row)">PathConfig</el-button>
                <el-button size="small" @click="resetPassword(row)">重置密码</el-button>
                <el-button v-if="row.status === 'active'" size="small" type="warning" @click="archiveUser(row)">归档</el-button>
                <el-button v-else size="small" type="success" @click="openRestore(row)">恢复</el-button>
              </template>
            </el-table-column>
          </el-table>
        </el-card>
      </el-tab-pane>

      <el-tab-pane label="状态" name="status">
        <el-card>
          <div class="toolbar">
            <el-button @click="refreshAll">刷新</el-button>
            <el-button type="warning" @click="expireArchives">检查归档到期</el-button>
          </div>
          <el-descriptions :column="3" border>
            <el-descriptions-item v-for="(value, key) in systemStatus" :key="key" :label="String(key)">
              {{ value }}
            </el-descriptions-item>
          </el-descriptions>
          <h3>Lost & found</h3>
          <el-table :data="lostFound" stripe>
            <el-table-column prop="user_id" label="用户 ID" min-width="260" />
            <el-table-column prop="generated_at" label="生成时间" min-width="190" />
            <el-table-column prop="status" label="状态" width="110" />
            <el-table-column label="操作" width="120">
              <template #default="{ row }">
                <el-button v-if="row.status === 'pending'" size="small" type="danger" @click="reclaimUser(row)">
                  回收
                </el-button>
              </template>
            </el-table-column>
          </el-table>
        </el-card>
      </el-tab-pane>

      <el-tab-pane label="冲突" name="conflicts">
        <el-card>
          <div class="toolbar">
            <el-input v-model="conflictUserID" placeholder="用户 ID" style="width: 380px" />
            <el-button @click="loadConflicts">加载冲突</el-button>
          </div>
          <el-table :data="conflicts" stripe>
            <el-table-column prop="path_config_id" label="PathConfig" min-width="180" />
            <el-table-column prop="save_type" label="类型" width="100" />
            <el-table-column prop="created_at" label="时间" min-width="190" />
            <el-table-column label="状态" width="100">
              <template #default="{ row }">{{ row.resolved_at ? "已裁决" : "待处理" }}</template>
            </el-table-column>
            <el-table-column label="操作" width="120">
              <template #default="{ row }">
                <el-button v-if="!row.resolved_at" size="small" type="primary" @click="resolveConflict(row)">标记裁决</el-button>
              </template>
            </el-table-column>
          </el-table>
        </el-card>
      </el-tab-pane>

      <el-tab-pane label="参考表" name="references">
        <el-card>
          <div class="toolbar">
            <el-button @click="loadReferences">刷新参考表</el-button>
            <el-button @click="clearReference">新建条目</el-button>
          </div>
          <el-alert type="warning" :closable="false" show-icon
            title="参考表只用于提示，永不自动写入 PathConfig；用户必须点击填入并确认。" />
          <div class="form-grid">
            <el-input v-model="referenceForm.entry_id" placeholder="entry_id（游戏/模拟器名称）" />
            <el-select v-model="referenceForm.platform">
              <el-option label="Windows" value="win" />
              <el-option label="Linux" value="linux" />
              <el-option label="Android" value="android" />
            </el-select>
            <el-select v-model="referenceForm.operation">
              <el-option label="追加" value="append" />
              <el-option label="覆盖内置" value="override" />
            </el-select>
            <el-input v-model="referenceForm.reference_path" placeholder="参考路径（纯文本，不自动应用）" />
            <el-input v-model="referenceForm.hint_text" placeholder="提示文字" />
            <el-switch v-model="referenceForm.enabled" active-text="启用" inactive-text="停用" />
          </div>
          <el-button type="primary" @click="saveReference">{{ referenceForm.id ? "更新" : "新增" }}参考条目</el-button>
          <el-table :data="references" stripe style="margin-top: 16px">
            <el-table-column prop="entry_id" label="条目" />
            <el-table-column prop="platform" label="平台" width="100" />
            <el-table-column prop="operation" label="操作" width="100" />
            <el-table-column prop="reference_path" label="参考路径" min-width="220" />
            <el-table-column prop="enabled" label="启用" width="80">
              <template #default="{ row }">{{ row.enabled ? "是" : "否" }}</template>
            </el-table-column>
            <el-table-column label="操作" width="150">
              <template #default="{ row }">
                <el-button size="small" @click="editReference(row)">编辑</el-button>
                <el-button size="small" type="danger" @click="deleteReference(row)">删除</el-button>
              </template>
            </el-table-column>
          </el-table>
        </el-card>
      </el-tab-pane>
    </el-tabs>

    <el-dialog v-model="editDialog" title="编辑用户" width="420px">
      <el-form label-position="top">
        <el-form-item label="用户名"><el-input v-model="editForm.username" /></el-form-item>
        <el-form-item label="角色">
          <el-select v-model="editForm.role">
            <el-option label="用户" value="user" />
            <el-option label="管理员" value="admin" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="editDialog = false">取消</el-button>
        <el-button type="primary" @click="saveEdit">保存</el-button>
      </template>
    </el-dialog>

    <el-dialog v-model="configsDialog" title="PathConfig" width="760px">
      <p v-if="configsUser">{{ configsUser.username }}</p>
      <el-table :data="userConfigs" stripe>
        <el-table-column prop="display_name" label="名称" />
        <el-table-column prop="save_type" label="类型" width="100" />
        <el-table-column prop="status" label="状态" width="100" />
        <el-table-column prop="config_id" label="ID" min-width="260" />
      </el-table>
    </el-dialog>

    <el-dialog v-model="restoreDialog" title="选择性恢复" width="620px">
      <p v-if="restoreUser">恢复用户 {{ restoreUser.username }}。不勾选则恢复全部 PathConfig。</p>
      <el-checkbox-group v-model="selectedConfigs">
        <el-checkbox v-for="config in restoreConfigs" :key="config.config_id" :value="config.config_id">
          {{ config.display_name }} · {{ config.save_type }} · {{ config.config_id }}
        </el-checkbox>
      </el-checkbox-group>
      <template #footer>
        <el-button @click="restoreDialog = false">取消</el-button>
        <el-button type="primary" @click="restoreSelected">恢复</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style>
body { margin: 0; background: #f5f7fb; color: #1f2937; font-family: Inter, "Segoe UI", sans-serif; }
.admin-page { max-width: 1280px; margin: 0 auto; padding: 24px; }
.login-page { min-height: 100vh; display: grid; place-items: center; background: linear-gradient(140deg, #0f172a, #1e3a8a); }
.login-card { width: min(380px, 92vw); }
.admin-header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 18px; }
.admin-header h1 { margin: 0 0 4px; font-size: 24px; }
.muted { color: #6b7280; font-size: 13px; }
.stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 12px; margin-bottom: 16px; }
.stat-label { color: #6b7280; font-size: 12px; text-transform: uppercase; }
.stat-value { font-size: 24px; font-weight: 700; margin-top: 4px; }
.toolbar { display: flex; gap: 8px; flex-wrap: wrap; margin-bottom: 14px; }
.form-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: 10px; margin: 14px 0; }
@media (max-width: 720px) { .admin-page { padding: 12px; } .admin-header { align-items: flex-start; gap: 12px; flex-direction: column; } }
</style>
