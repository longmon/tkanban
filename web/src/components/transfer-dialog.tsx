import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ArrowRightLeft, CircleCheck, Loader2, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ApiError, get, post, qs } from "../api";
import { invalidateFeeds } from "../lib/feed-store";
import { invalidateNotifications } from "../lib/notifications";
import { invalidateSummary } from "../lib/summary";
import { SLUG_RE } from "../pages/home";
import {
  ErrorBox,
  Field,
  FormDialog,
  loadMyProjects,
  NativeSelect,
  Notice,
  refreshBugSummary,
  toast,
  useAction,
  useMyProjects,
  useSession,
} from "../ui";
import type {
  BatchKbRes,
  BatchPagesRes,
  BatchProjectsRes,
  KbEntry,
  KbSourceType,
  Org,
  Page,
  Paged,
  Project,
  ProjectSlugConflict,
  ProjectTransferImpact,
  ProjectTransferRes,
} from "../types";

export interface TransferProjectItem {
  id: string;
  name: string;
  slug: string;
}

export interface TransferKbItem {
  id: string;
  sourceType: KbSourceType;
}

export type TransferDialogProps =
  | {
      open?: boolean;
      onClose: () => void;
      mode: "project";
      sourceOrgId: string;
      projects: TransferProjectItem[];
      onSuccess?: (result: ProjectTransferRes | BatchProjectsRes, targetOrg: Org) => void;
    }
  | {
      open?: boolean;
      onClose: () => void;
      mode: "page";
      sourceOrgId?: string;
      sourceProjectId?: string;
      sourceProjectIds?: (string | null | undefined)[];
      excludeProjectIds?: string[];
      pageIds: string[];
      onSuccess?: (info: {
        targetOrg: Org;
        targetProject: { id: string; name: string; slug: string };
        result: Page | BatchPagesRes;
      }) => void;
    }
  | {
      open?: boolean;
      onClose: () => void;
      mode: "kb";
      sourceOrgId: string;
      /** 全部选中条目同属一个项目时传项目 id；同属工作区公共库时传 null；来源混合时传 undefined */
      sourceProjectId?: string | null;
      sourceProjectIds?: (string | null | undefined)[];
      excludeProjectIds?: string[];
      entries: TransferKbItem[];
      onSuccess?: (info: {
        targetOrg: Org;
        targetProjectId: string | null;
        result: KbEntry | BatchKbRes;
      }) => void;
    };

/** NativeSelect 会过滤掉 value === "" 的占位项，公共库使用非空哨兵值映射为 null */
const ORG_PUBLIC_VALUE = "__org_public__";

const isOrgAdmin = (o: Pick<Org, "my_role">) => o.my_role === "owner" || o.my_role === "admin";

export function TransferDialog(props: TransferDialogProps) {
  if (props.open === false) return null;
  if (props.mode === "project") return <ProjectTransferDialog {...props} />;
  if (props.mode === "page") return <PageTransferDialog {...props} />;
  return <KbTransferDialog {...props} />;
}

type ConflictInfo = { oldSlug: string; suggestedSlug: string };

function ProjectTransferDialog({
  onClose,
  sourceOrgId,
  projects,
  onSuccess,
}: Extract<TransferDialogProps, { mode: "project" }>) {
  const { me } = useSession();
  const orgs = me?.orgs ?? [];
  const targetOrgs = useMemo(
    () => orgs.filter((o) => isOrgAdmin(o) && o.id !== sourceOrgId),
    [orgs, sourceOrgId],
  );
  const [targetOrgId, setTargetOrgId] = useState(() => targetOrgs[0]?.id ?? "");

  // 若异步刷新会话后选中项失效，自动对齐到首个可用目标工作区
  useEffect(() => {
    if (!targetOrgs.some((o) => o.id === targetOrgId)) {
      setTargetOrgId(targetOrgs[0]?.id ?? "");
    }
  }, [targetOrgs, targetOrgId]);

  const [preview, setPreview] = useState<ProjectTransferImpact | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<unknown>();
  const [conflictMap, setConflictMap] = useState<Record<string, ConflictInfo>>({});
  const [slugOverrides, setSlugOverrides] = useState<Record<string, string>>({});
  const previewSeq = useRef(0);
  const act = useAction();

  const projectIdsKey = projects.map((p) => p.id).join(",");

  useEffect(() => {
    setPreview(null);
    setPreviewError(undefined);
    setConflictMap({});
    setSlugOverrides({});
    act.setError(undefined);

    if (!targetOrgId || projects.length === 0) {
      setPreviewLoading(false);
      return;
    }

    const seq = ++previewSeq.current;
    setPreviewLoading(true);
    const timer = window.setTimeout(() => {
      const runPreview = async () => {
        try {
          if (projects.length === 1) {
            const p = projects[0];
            const res = await post<ProjectTransferRes>(`/projects/${p.id}/transfer`, {
              target_org_id: targetOrgId,
              dry_run: true,
            });
            if (previewSeq.current !== seq) return;
            setPreview(res.impact);
            if (res.impact.slug_conflict) {
              const suggested = res.impact.suggested_slug || `${p.slug}-2`;
              setConflictMap({ [p.id]: { oldSlug: p.slug, suggestedSlug: suggested } });
              setSlugOverrides({ [p.id]: suggested });
            }
          } else {
            const res = await post<BatchProjectsRes>(`/orgs/${sourceOrgId}/projects/batch`, {
              action: "transfer",
              project_ids: projects.map((p) => p.id),
              target_org_id: targetOrgId,
              dry_run: true,
            });
            if (previewSeq.current !== seq) return;
            setPreview(res.impact ?? null);
            if (res.conflicts?.length) {
              const nextConflicts: Record<string, ConflictInfo> = {};
              const nextOverrides: Record<string, string> = {};
              for (const c of res.conflicts) {
                nextConflicts[c.project_id] = {
                  oldSlug: c.slug,
                  suggestedSlug: c.suggested_slug,
                };
                nextOverrides[c.project_id] = c.suggested_slug;
              }
              setConflictMap(nextConflicts);
              setSlugOverrides(nextOverrides);
            }
          }
        } catch (e) {
          if (previewSeq.current === seq) setPreviewError(e);
        } finally {
          if (previewSeq.current === seq) setPreviewLoading(false);
        }
      };
      void runPreview();
    }, 150);

    return () => {
      window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [targetOrgId, sourceOrgId, projectIdsKey]);

  const conflictEntries = projects.filter((p) => !!conflictMap[p.id]);
  const slugErrors = useMemo(() => {
    const errs: Record<string, string> = {};
    const effective = new Map<string, string[]>();
    for (const p of projects) {
      const hasConflict = !!conflictMap[p.id];
      const raw = (hasConflict ? (slugOverrides[p.id] ?? "") : (slugOverrides[p.id] ?? p.slug)).trim();
      if (hasConflict && !raw) {
        errs[p.id] = "请填写新的项目标识（slug）";
        continue;
      }
      if (raw && !SLUG_RE.test(raw)) {
        errs[p.id] = "仅支持小写字母、数字和单个连字符，且不能以连字符开头或结尾";
        continue;
      }
      if (raw) {
        const list = effective.get(raw) ?? [];
        list.push(p.id);
        effective.set(raw, list);
      }
    }
    for (const [, ids] of effective) {
      if (ids.length > 1) {
        for (const id of ids) {
          if (!errs[id]) errs[id] = "同批转移项目的目标标识不能重复";
        }
      }
    }
    return errs;
  }, [projects, conflictMap, slugOverrides]);

  const hasSlugErrors = Object.keys(slugErrors).length > 0;
  const targetOrg = targetOrgs.find((o) => o.id === targetOrgId);
  const canSubmit = !!targetOrg && projects.length > 0 && !previewLoading && !previewError && !hasSlugErrors;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!canSubmit || !targetOrg) return;

    void act.run(async () => {
      try {
        let res: ProjectTransferRes | BatchProjectsRes;
        if (projects.length === 1) {
          const p = projects[0];
          const override = slugOverrides[p.id]?.trim();
          res = await post<ProjectTransferRes>(`/projects/${p.id}/transfer`, {
            target_org_id: targetOrg.id,
            ...(override && (conflictMap[p.id] || override !== p.slug) ? { new_slug: override } : {}),
            dry_run: false,
          });
        } else {
          const overrides: Record<string, string> = {};
          for (const p of projects) {
            const val = slugOverrides[p.id]?.trim();
            if (val && (conflictMap[p.id] || val !== p.slug)) {
              overrides[p.id] = val;
            }
          }
          res = await post<BatchProjectsRes>(`/orgs/${sourceOrgId}/projects/batch`, {
            action: "transfer",
            project_ids: projects.map((p) => p.id),
            target_org_id: targetOrg.id,
            ...(Object.keys(overrides).length > 0 ? { slug_overrides: overrides } : {}),
            dry_run: false,
          });
        }

        await loadMyProjects(true);
        refreshBugSummary();
        invalidateFeeds();
        invalidateNotifications();

        toast.ok(
          projects.length === 1
            ? `已将项目「${projects[0].name}」转移至「${targetOrg.name}」`
            : `已将 ${projects.length} 个项目转移至「${targetOrg.name}」`,
        );
        onSuccess?.(res, targetOrg);
        onClose();
      } catch (err) {
        if (err instanceof ApiError && err.status === 409 && err.code === "slug_taken") {
          const details = err.details as {
            suggested_slug?: string;
            conflicts?: ProjectSlugConflict[];
          } | null;
          if (projects.length === 1) {
            const p = projects[0];
            const suggested = details?.suggested_slug || `${p.slug}-2`;
            setConflictMap((prev) => ({
              ...prev,
              [p.id]: { oldSlug: p.slug, suggestedSlug: suggested },
            }));
            setSlugOverrides((prev) => ({
              ...prev,
              [p.id]: prev[p.id]?.trim() || suggested,
            }));
          } else if (details?.conflicts?.length) {
            setConflictMap((prev) => {
              const next = { ...prev };
              for (const c of details.conflicts!) {
                next[c.project_id] = { oldSlug: c.slug, suggestedSlug: c.suggested_slug };
              }
              return next;
            });
            setSlugOverrides((prev) => {
              const next = { ...prev };
              for (const c of details.conflicts!) {
                if (!next[c.project_id]?.trim()) next[c.project_id] = c.suggested_slug;
              }
              return next;
            });
          }
        }
        throw err;
      }
    });
  };

  const title =
    projects.length === 1
      ? `转移项目「${projects[0].name}」`
      : `批量转移 ${projects.length} 个项目`;

  return (
    <FormDialog
      onClose={onClose}
      wide
      title={title}
      desc="项目下的页面、需求、Bug、编号、分享链接与附件将原地保留 ID 迁移至目标工作区。"
    >
      <form onSubmit={submit} className="form">
        {targetOrgs.length === 0 ? (
          <Notice tone="warning">
            你需要在至少两个工作区担任管理员（所有者或管理员）才能跨工作区转移项目。
          </Notice>
        ) : (
          <>
            <Field label="目标工作区">
              <NativeSelect
                aria-label="目标工作区"
                value={targetOrgId}
                onChange={setTargetOrgId}
                options={targetOrgs.map((o) => [o.id, `${o.name}（${o.slug}）`])}
              />
            </Field>

            {previewLoading && (
              <div className="flex items-center gap-2 rounded-lg border bg-muted/30 px-3 py-2.5 text-[13px] text-muted-foreground">
                <Loader2 className="size-4 animate-spin" />
                正在预检迁移影响与标识冲突…
              </div>
            )}

            <ErrorBox error={previewError} />

            {preview && <ImpactSummary impact={preview} />}

            {conflictEntries.length > 0 && (
              <div className="grid gap-3 rounded-lg border border-warning/40 bg-warning/8 p-3.5">
                <div className="flex items-center gap-2 text-[13px] font-semibold">
                  <TriangleAlert className="size-4 shrink-0 text-warning" />
                  目标工作区已存在同标识（slug）项目，请修改后提交
                </div>
                {conflictEntries.map((p) => {
                  const errText = slugErrors[p.id];
                  const val = slugOverrides[p.id] ?? "";
                  return (
                    <Field
                      key={p.id}
                      label={
                        conflictEntries.length === 1
                          ? "新项目标识（slug）"
                          : `项目「${p.name}」的新标识（原：${p.slug}）`
                      }
                      hint={
                        errText ? (
                          <span className="text-destructive">{errText}</span>
                        ) : (
                          `已预填建议值：${conflictMap[p.id]?.suggestedSlug}`
                        )
                      }
                    >
                      <Input
                        required
                        value={val}
                        aria-invalid={!!errText}
                        className="font-mono"
                        placeholder={conflictMap[p.id]?.suggestedSlug}
                        onChange={(e) =>
                          setSlugOverrides((prev) => ({ ...prev, [p.id]: e.target.value }))
                        }
                      />
                    </Field>
                  );
                })}
              </div>
            )}
          </>
        )}

        <ErrorBox error={act.error} />

        <div className="form-actions">
          <Button type="button" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button type="submit" loading={act.busy} disabled={!canSubmit || act.busy}>
            <ArrowRightLeft />
            确认转移
          </Button>
        </div>
      </form>
    </FormDialog>
  );
}

function ImpactSummary({ impact }: { impact: ProjectTransferImpact }) {
  const cleanups: string[] = [];
  if (impact.removed_project_members > 0) {
    cleanups.push(
      `将剔除 ${impact.removed_project_members} 名非目标工作区成员（及其未归属目标工作区的指派/评审/认领）`,
    );
  }
  if (impact.removed_org_groups > 0) {
    cleanups.push(
      `将解绑 ${impact.removed_org_groups} 个原工作区组织级群组授权（无剩余群组的页面将自动降级为「项目成员」可见）`,
    );
  }
  if (impact.removed_cross_project_links > 0) {
    cleanups.push(`将解除 ${impact.removed_cross_project_links} 条跨项目需求关联`);
  }
  if (impact.revoked_pats > 0) {
    cleanups.push(`将吊销 ${impact.revoked_pats} 个绑定原项目的个人访问令牌（PAT）`);
  }
  if (impact.removed_webhooks > 0) {
    const names = impact.webhook_conflict_names?.length
      ? `（${impact.webhook_conflict_names.join("、")}）`
      : "";
    cleanups.push(`将清理 ${impact.removed_webhooks} 个指纹冲突的 IM 机器人${names}`);
  }

  return (
    <div className="grid gap-2 rounded-lg border bg-muted/40 p-3.5 text-[13px]">
      <div className="font-semibold">迁移影响预览</div>
      <div className="text-muted-foreground tabular-nums">
        将一并迁移：页面 <b className="text-foreground">{impact.pages_count}</b> 个 · 需求{" "}
        <b className="text-foreground">{impact.stories_count}</b> 条 · Bug{" "}
        <b className="text-foreground">{impact.bugs_count}</b> 条 · 知识库{" "}
        <b className="text-foreground">{impact.kb_entries_count}</b> 条
      </div>
      {cleanups.length > 0 ? (
        <ul className="grid gap-1 text-xs text-muted-foreground">
          {cleanups.map((line) => (
            <li key={line} className="flex items-start gap-1.5">
              <TriangleAlert className="mt-0.5 size-3.5 shrink-0 text-warning" />
              <span>{line}</span>
            </li>
          ))}
        </ul>
      ) : (
        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <CircleCheck className="size-3.5 shrink-0 text-success" />
          无非目标成员、组织级群组、跨项目关联、项目令牌或机器人冲突。
        </div>
      )}
    </div>
  );
}

/** 结合 /me/projects 与组织管理员全量项目列表，为页面/知识库转移提供完整可选项目 */
function useTargetOrgProjects(targetOrgId: string, excludeProjectIds?: string[]) {
  const { me } = useSession();
  const myProjectsQuery = useMyProjects();
  const [adminCache, setAdminCache] = useState<Record<string, Project[]>>({});
  const [loadingOrgId, setLoadingOrgId] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<unknown>();

  const org = me?.orgs.find((o) => o.id === targetOrgId);
  const admin = !!org && isOrgAdmin(org);

  useEffect(() => {
    if (!targetOrgId || !admin || adminCache[targetOrgId]) return;
    let active = true;
    setLoadingOrgId(targetOrgId);
    setLoadError(undefined);
    const loadAll = async () => {
      const all: Project[] = [];
      let cursor: string | null = null;
      do {
        const res: Paged<Project> = await get(
          `/orgs/${targetOrgId}/projects${qs({ limit: 200, cursor })}`,
        );
        if (!active) return;
        all.push(...res.items);
        cursor = res.next_cursor;
      } while (cursor);
      if (!active) return;
      setAdminCache((prev) => ({ ...prev, [targetOrgId]: all }));
    };
    loadAll()
      .catch((e) => {
        if (active) setLoadError(e);
      })
      .finally(() => {
        if (active) setLoadingOrgId((cur) => (cur === targetOrgId ? null : cur));
      });
    return () => {
      active = false;
    };
  }, [targetOrgId, admin, adminCache]);

  const excludeKey = excludeProjectIds?.join(",") ?? "";
  const projects = useMemo(() => {
    if (!targetOrgId) return [];
    const excluded = new Set(excludeKey ? excludeKey.split(",") : []);
    const byId = new Map<string, { id: string; name: string; slug: string }>();
    for (const p of myProjectsQuery.data ?? []) {
      if (p.org.id === targetOrgId && (admin || p.role === "admin" || p.role === "editor")) {
        if (!excluded.has(p.id)) byId.set(p.id, { id: p.id, name: p.name, slug: p.slug });
      }
    }
    for (const p of adminCache[targetOrgId] ?? []) {
      if (!excluded.has(p.id)) byId.set(p.id, { id: p.id, name: p.name, slug: p.slug });
    }
    return [...byId.values()];
  }, [targetOrgId, admin, myProjectsQuery.data, adminCache, excludeKey]);

  return {
    projects,
    loading: myProjectsQuery.loading || loadingOrgId === targetOrgId,
    error: loadError,
  };
}

function resolveSingleSourceProject(
  sourceProjectId: string | null | undefined,
  sourceProjectIds?: (string | null | undefined)[],
): string | null | undefined {
  if (sourceProjectIds && sourceProjectIds.length > 0) {
    const uniq = new Set(sourceProjectIds);
    return uniq.size === 1 ? ([...uniq][0] ?? null) : undefined;
  }
  return sourceProjectId;
}

function PageTransferDialog({
  onClose,
  sourceOrgId,
  sourceProjectId,
  sourceProjectIds,
  excludeProjectIds,
  pageIds,
  onSuccess,
}: Extract<TransferDialogProps, { mode: "page" }>) {
  const { me } = useSession();
  const orgs = me?.orgs ?? [];
  const myProjectsQuery = useMyProjects();
  const myProjects = myProjectsQuery.data ?? [];

  const effectiveExcludeIds = useMemo(() => {
    if (excludeProjectIds) return excludeProjectIds;
    const single = resolveSingleSourceProject(sourceProjectId, sourceProjectIds);
    return typeof single === "string" ? [single] : [];
  }, [excludeProjectIds, sourceProjectId, sourceProjectIds]);
  const excludeSet = useMemo(() => new Set(effectiveExcludeIds), [effectiveExcludeIds]);

  // 列出存在至少 1 个我有发布权项目的工作区（组织管理员允许先选中并拉取全量活跃项目）
  const candidateOrgs = useMemo(() => {
    return orgs.filter((o) => {
      if (isOrgAdmin(o)) return true;
      return myProjects.some(
        (p) =>
          p.org.id === o.id &&
          (p.role === "admin" || p.role === "editor") &&
          !excludeSet.has(p.id),
      );
    });
  }, [orgs, myProjects, excludeSet]);

  const [targetOrgId, setTargetOrgId] = useState("");
  const [targetProjectId, setTargetProjectId] = useState("");
  const act = useAction();

  // 初始化默认目标工作区：优先选有可用其他项目的当前工作区，否则选第一个有可用项目的工作区
  useEffect(() => {
    if (targetOrgId && candidateOrgs.some((o) => o.id === targetOrgId)) return;
    const hasOtherIn = (oid: string) =>
      myProjects.some(
        (p) =>
          p.org.id === oid &&
          (p.role === "admin" || p.role === "editor") &&
          !excludeSet.has(p.id),
      );
    const preferred =
      (sourceOrgId &&
        candidateOrgs.some((o) => o.id === sourceOrgId) &&
        hasOtherIn(sourceOrgId) &&
        sourceOrgId) ||
      candidateOrgs.find((o) => hasOtherIn(o.id))?.id ||
      candidateOrgs[0]?.id ||
      "";
    setTargetOrgId(preferred);
  }, [candidateOrgs, myProjects, sourceOrgId, excludeSet, targetOrgId]);

  const targetProjState = useTargetOrgProjects(targetOrgId, effectiveExcludeIds);
  const targetProjects = targetProjState.projects;

  useEffect(() => {
    if (!targetProjects.some((p) => p.id === targetProjectId)) {
      setTargetProjectId(targetProjects[0]?.id ?? "");
    }
  }, [targetProjects, targetProjectId]);

  const targetOrg = candidateOrgs.find((o) => o.id === targetOrgId);
  const targetProject = targetProjects.find((p) => p.id === targetProjectId);
  const isCrossWorkspace = !!sourceOrgId && !!targetOrgId && targetOrgId !== sourceOrgId;
  const canSubmit =
    pageIds.length > 0 &&
    !!targetOrg &&
    !!targetProject &&
    !targetProjState.loading;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!canSubmit || !targetOrg || !targetProject) return;

    void act.run(async () => {
      let res: Page | BatchPagesRes;
      if (pageIds.length === 1) {
        res = await post<Page>(`/pages/${pageIds[0]}/transfer`, {
          target_org_id: targetOrg.id,
          target_project_id: targetProject.id,
        });
      } else {
        res = await post<BatchPagesRes>("/pages/batch", {
          action: "transfer",
          page_ids: pageIds,
          target_org_id: targetOrg.id,
          target_project_id: targetProject.id,
        });
      }

      await loadMyProjects(true);
      invalidateSummary();
      invalidateFeeds();
      invalidateNotifications();

      toast.ok(
        pageIds.length === 1
          ? `页面已转移至「${targetOrg.name} / ${targetProject.name}」`
          : `已将 ${pageIds.length} 个页面转移至「${targetOrg.name} / ${targetProject.name}」`,
      );
      onSuccess?.({ targetOrg, targetProject, result: res });
      onClose();
    });
  };

  return (
    <FormDialog
      onClose={onClose}
      title={pageIds.length === 1 ? "转移页面" : `批量转移 ${pageIds.length} 个页面`}
      desc="支持同工作区跨项目整理或跨工作区转移；需求与 Bug 需通过转移所属项目整体迁移。"
    >
      <form onSubmit={submit} className="form">
        {candidateOrgs.length === 0 ? (
          <Notice tone="warning">
            没有可用的目标工作区或项目：你需要在目标项目拥有编辑（Editor）或管理员权限。
          </Notice>
        ) : (
          <>
            <Field label="目标工作区">
              <NativeSelect
                aria-label="目标工作区"
                value={targetOrgId}
                onChange={setTargetOrgId}
                options={candidateOrgs.map((o) => [o.id, `${o.name}（${o.slug}）`])}
              />
            </Field>
            <Field label="目标项目">
              <NativeSelect
                aria-label="目标项目"
                value={targetProjectId}
                disabled={targetProjState.loading || targetProjects.length === 0}
                onChange={setTargetProjectId}
                options={
                  targetProjState.loading
                    ? [["", "加载项目中…"]]
                    : targetProjects.length === 0
                      ? [["", "该工作区暂无可转入的目标项目"]]
                      : targetProjects.map((p) => [p.id, `${p.name}（${p.slug}）`])
                }
              />
            </Field>
            <ErrorBox error={targetProjState.error} />
            {!targetProjState.loading && targetOrg && targetProjects.length === 0 && (
              <Notice tone="info">
                工作区「{targetOrg.name}」下暂无其他可转入的目标项目，请切换目标工作区或先创建项目。
              </Notice>
            )}
            {isCrossWorkspace && (
              <Notice tone="info">
                跨工作区转移后，页面链接保持不变；原工作区的群组可见范围将自动收窄为目标项目成员可见，与原工作区需求的关联将解除。
              </Notice>
            )}
          </>
        )}

        <ErrorBox error={act.error} />

        <div className="form-actions">
          <Button type="button" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button type="submit" loading={act.busy} disabled={!canSubmit || act.busy}>
            <ArrowRightLeft />
            确认转移
          </Button>
        </div>
      </form>
    </FormDialog>
  );
}

function KbTransferDialog({
  onClose,
  sourceOrgId,
  sourceProjectId,
  sourceProjectIds,
  excludeProjectIds,
  entries,
  onSuccess,
}: Extract<TransferDialogProps, { mode: "kb" }>) {
  const { me } = useSession();
  const orgs = me?.orgs ?? [];
  const [targetOrgId, setTargetOrgId] = useState(() =>
    orgs.some((o) => o.id === sourceOrgId) ? sourceOrgId : (orgs[0]?.id ?? ""),
  );
  const [targetValue, setTargetValue] = useState("");
  const act = useAction();

  useEffect(() => {
    if (!orgs.some((o) => o.id === targetOrgId)) {
      setTargetOrgId(orgs[0]?.id ?? "");
    }
  }, [orgs, targetOrgId]);

  const effectiveSourceProjectId = resolveSingleSourceProject(sourceProjectId, sourceProjectIds);
  const sameOrg = targetOrgId === sourceOrgId;
  const effectiveExcludeIds = useMemo(() => {
    if (excludeProjectIds) return excludeProjectIds;
    return sameOrg && typeof effectiveSourceProjectId === "string" ? [effectiveSourceProjectId] : [];
  }, [excludeProjectIds, sameOrg, effectiveSourceProjectId]);

  const targetProjState = useTargetOrgProjects(targetOrgId, effectiveExcludeIds);

  const ownershipOptions = useMemo<[string, string][]>(() => {
    if (!targetOrgId) return [];
    const opts: [string, string][] = [];
    // 若全部选中条目本就归属该工作区公共库，排除同源公共库选项
    if (!(sameOrg && effectiveSourceProjectId === null)) {
      opts.push([ORG_PUBLIC_VALUE, "工作区公共库（全体成员可见）"]);
    }
    for (const p of targetProjState.projects) {
      opts.push([p.id, `${p.name}（${p.slug}）`]);
    }
    return opts;
  }, [targetOrgId, sameOrg, effectiveSourceProjectId, targetProjState.projects]);

  useEffect(() => {
    if (!ownershipOptions.some(([v]) => v === targetValue)) {
      setTargetValue(ownershipOptions[0]?.[0] ?? "");
    }
  }, [ownershipOptions, targetValue]);

  const targetOrg = orgs.find((o) => o.id === targetOrgId);
  const hasDerived = entries.some((e) => e.sourceType !== "submitted");
  const canSubmit =
    entries.length > 0 &&
    !!targetOrg &&
    !!targetValue &&
    !targetProjState.loading;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!canSubmit || !targetOrg) return;

    const targetProjectId = targetValue === ORG_PUBLIC_VALUE ? null : targetValue;

    void act.run(async () => {
      let res: KbEntry | BatchKbRes;
      if (entries.length === 1) {
        res = await post<KbEntry>(`/kb/${entries[0].id}/transfer`, {
          target_org_id: targetOrg.id,
          target_project_id: targetProjectId,
        });
      } else {
        res = await post<BatchKbRes>("/kb/batch", {
          action: "transfer",
          ids: entries.map((x) => x.id),
          target_org_id: targetOrg.id,
          target_project_id: targetProjectId,
        });
      }

      invalidateSummary();

      const destLabel =
        targetProjectId === null
          ? `${targetOrg.name} / 工作区公共库`
          : `${targetOrg.name} / ${targetProjState.projects.find((p) => p.id === targetProjectId)?.name ?? "目标项目"}`;
      toast.ok(
        entries.length === 1
          ? `知识条目已转移至「${destLabel}」`
          : `已将 ${entries.length} 条知识条目转移至「${destLabel}」`,
      );
      onSuccess?.({ targetOrg, targetProjectId, result: res });
      onClose();
    });
  };

  return (
    <FormDialog
      onClose={onClose}
      title={entries.length === 1 ? "转移知识条目" : `批量转移 ${entries.length} 条知识条目`}
      desc="可将知识条目整理到指定项目或工作区公共库（全体工作区成员可见）。"
    >
      <form onSubmit={submit} className="form">
        {orgs.length === 0 ? (
          <Notice tone="warning">你还没有加入任何工作区。</Notice>
        ) : (
          <>
            <Field label="目标工作区">
              <NativeSelect
                aria-label="目标工作区"
                value={targetOrgId}
                onChange={setTargetOrgId}
                options={orgs.map((o) => [o.id, `${o.name}（${o.slug}）`])}
              />
            </Field>
            <Field label="目标归属">
              <NativeSelect
                aria-label="目标归属"
                value={targetValue}
                disabled={targetProjState.loading || ownershipOptions.length === 0}
                onChange={setTargetValue}
                options={
                  targetProjState.loading
                    ? [["", "加载可选项目中…"]]
                    : ownershipOptions.length === 0
                      ? [["", "暂无可转入的目标项目"]]
                      : ownershipOptions
                }
              />
            </Field>
            <ErrorBox error={targetProjState.error} />
            {!targetProjState.loading && ownershipOptions.length === 0 && (
              <Notice tone="info">
                当前条目已在「{targetOrg?.name}」的工作区公共库，且该工作区暂无你有编辑权限的项目，请切换其他目标工作区。
              </Notice>
            )}
            {hasDerived && (
              <Notice tone="info">
                所选条目包含从页面/需求/Bug 提炼的内容，转移后将解耦为独立知识条目（保留全部标题、摘要与标签）。
              </Notice>
            )}
          </>
        )}

        <ErrorBox error={act.error} />

        <div className="form-actions">
          <Button type="button" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button type="submit" loading={act.busy} disabled={!canSubmit || act.busy}>
            <ArrowRightLeft />
            确认转移
          </Button>
        </div>
      </form>
    </FormDialog>
  );
}
