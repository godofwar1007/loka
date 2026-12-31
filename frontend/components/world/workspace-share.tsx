"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { motion } from "motion/react";
import { useQuery } from "@tanstack/react-query";
import { Check, Globe, Link as LinkIcon, Lock, SignOut, Trash, UserPlus } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { qk } from "@/lib/query-keys";
import { useCopy } from "@/lib/copy";
import { takeEscape } from "@/lib/escape";
import { workspaceHref } from "@/lib/feature-links";
import { reportsApi, type MemberRole, type ReportDetail, type ReportMember } from "@/lib/reports";
import { worldApi, type Person } from "@/lib/world";
import { PersonAvatar } from "./channel-ui";
import { WSelect, Segmented } from "./controls";
import { MODAL_MOTION, SCRIM_MOTION } from "./motion";
import { InfoNote, ListEmpty, ModalHeader } from "./settings-shell";
import { BTN_DANGER_GHOST, BTN_GHOST, BTN_SECONDARY, BTN_SM, MODAL, PILL_NEUTRAL, SCRIM_PHONE } from "./styles";
import { Shimmer } from "./work-ui";

const ROLE_OPTIONS = [
  { value: "edit", label: "Can edit" },
  { value: "view", label: "Can view" },
];

const roleLabel = (role: MemberRole) => (role === "edit" ? "Can edit" : "Can view");
const nameOf = (p: { name: string | null; email?: string | null }) => p.name?.trim() || p.email?.trim() || "Someone";

export function ShareDialog({
  detail,
  meId,
  onClose,
  onChanged,
  onLeft,
}: {
  detail: ReportDetail;
  meId: string | null;
  onClose: () => void;
  onChanged: () => void;
  onLeft: () => void;
}) {
  const report = detail.report;
  const manage = detail.can_manage === true;
  const [members, setMembers] = useState<ReportMember[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [role, setRole] = useState<MemberRole>("edit");
  const [picked, setPicked] = useState("");
  const [copied, copy] = useCopy();
  const box = useRef<HTMLDivElement>(null);
  const peopleQuery = useQuery({ queryKey: qk.people(), queryFn: () => worldApi.people(), enabled: manage });
  const people: Person[] = peopleQuery.data ?? [];

  const load = useCallback(() => {
    reportsApi
      .members(report.id)
      .then((r) => setMembers(r.members))
      .catch(() => setError("Could not load who this is shared with."));
  }, [report.id]);
  useEffect(() => load(), [load]);

  useEffect(() => {
    box.current?.querySelector<HTMLElement>("button, [role=combobox]")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || document.querySelector("[data-radix-popper-content-wrapper]")) return;
      takeEscape(e);
      e.stopImmediatePropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  const act = async (key: string, run: () => Promise<unknown>, failed: string) => {
    setBusy(key);
    setError(null);
    try {
      await run();
      load();
      onChanged();
      return true;
    } catch {
      setError(failed);
      return false;
    } finally {
      setBusy(null);
    }
  };

  const add = (userId: string) => {
    setPicked("");
    void act(`add:${userId}`, () => reportsApi.setMember(report.id, userId, role), "Could not share with that person. Try again.");
  };
  const leave = async () => {
    if (!meId) return;
    if (await act("leave", () => reportsApi.removeMember(report.id, meId), "Could not leave this workspace. Try again.")) onLeft();
  };
  const setVisibility = (visibility: "private" | "public") => {
    if (visibility === report.visibility) return;
    void act("visibility", () => reportsApi.update(report.id, { visibility }), "Could not change who can read it. Try again.");
  };

  const ownerId = report.owner_user_id;
  const ownerName = detail.owner?.name?.trim() || (ownerId === meId ? "You" : "The owner");
  const taken = new Set([ownerId, ...(members ?? []).map((m) => m.user_id)]);
  const options = people.filter((p) => !taken.has(p.id)).map((p) => ({ value: p.id, label: nameOf(p), hint: p.email ?? undefined }));
  const mine = detail.access === "member";

  return (
    <motion.div {...SCRIM_MOTION} data-board-dialog className={cn("absolute inset-0 z-40 flex items-center justify-center bg-w-scrim/55 p-3 sm:p-6", SCRIM_PHONE)} onClick={onClose}>
      <motion.div
        {...MODAL_MOTION}
        ref={box}
        role="dialog"
        aria-modal="true"
        aria-label="Share this workspace"
        onClick={(e) => e.stopPropagation()}
        className={cn(MODAL, "flex max-h-[min(88dvh,46rem)] max-w-lg flex-col overflow-hidden p-0 outline-hidden")}
      >
        <ModalHeader section="Share" icon={Globe} title={report.title} onClose={onClose} />
        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-4 py-4 sm:px-5">
          {manage && (
            <section className="space-y-2">
              <h3 className="text-w-sm font-semibold text-w-strong">Add people from your organization</h3>
              <div className="flex flex-wrap items-center gap-2">
                {peopleQuery.isPending ? (
                  <p className="min-w-0 flex-1 text-w-sm text-w-muted"><Shimmer>Loading people</Shimmer></p>
                ) : options.length > 0 ? (
                  <WSelect value={picked} onChange={add} options={options} placeholder="Add a person" ariaLabel="Person to share with" icon={<UserPlus size={14} weight="bold" />} className="min-w-0 flex-1" />
                ) : (
                  <p className="min-w-0 flex-1 text-w-sm text-w-muted">{people.length ? "Everyone in your organization already has access." : "No one else is in your organization yet."}</p>
                )}
                <WSelect value={role} onChange={(v) => setRole(v === "view" ? "view" : "edit")} options={ROLE_OPTIONS} ariaLabel="Access for the person you add" className="w-32" />
              </div>
              <p className="text-w-xs text-w-muted">People who can edit move and change things on the board, leave marks and guide its task. People who can view only look.</p>
            </section>
          )}

          <section className="space-y-2">
            <h3 className="text-w-sm font-semibold text-w-strong">People with access</h3>
            <ul className="space-y-1">
              <li className="flex min-w-0 items-center gap-2.5 rounded-lg px-1 py-1">
                <PersonAvatar id={ownerId} name={ownerName} size={28} />
                <span className="min-w-0 flex-1 truncate text-w-sm text-w-strong">{ownerName}{ownerId === meId && ownerName !== "You" ? " (you)" : ""}</span>
                <span className={PILL_NEUTRAL}>Owner</span>
              </li>
              {members === null && !error && (
                <li className="px-1 py-1 text-w-sm text-w-muted"><Shimmer>Loading people</Shimmer></li>
              )}
              {(members ?? []).map((m) => {
                const name = nameOf(m);
                const self = m.user_id === meId;
                return (
                  <li key={m.user_id} className="flex min-w-0 items-center gap-2.5 rounded-lg px-1 py-1">
                    <PersonAvatar id={m.user_id} name={name} size={28} />
                    <span className="min-w-0 flex-1 truncate text-w-sm text-w-strong">{name}{self ? " (you)" : ""}</span>
                    {manage ? (
                      <>
                        <WSelect
                          size="sm"
                          value={m.role}
                          disabled={busy !== null}
                          onChange={(v) => v !== m.role && void act(`role:${m.user_id}`, () => reportsApi.setMember(report.id, m.user_id, v === "view" ? "view" : "edit"), "Could not change their access. Try again.")}
                          options={ROLE_OPTIONS}
                          ariaLabel={`Access for ${name}`}
                          className="w-28"
                        />
                        <button
                          type="button"
                          disabled={busy !== null}
                          onClick={() => void act(`remove:${m.user_id}`, () => reportsApi.removeMember(report.id, m.user_id), "Could not remove them. Try again.")}
                          aria-label={`Remove ${name}`}
                          title="Remove"
                          className={cn(BTN_DANGER_GHOST, "h-8 w-8 p-0")}
                        >
                          <Trash size={14} weight="bold" />
                        </button>
                      </>
                    ) : (
                      <span className={PILL_NEUTRAL}>{roleLabel(m.role)}</span>
                    )}
                  </li>
                );
              })}
              {members !== null && members.length === 0 && (
                <ListEmpty as="li" className="px-1 py-1">{manage ? "People you share this board with show up here." : "No one else has been added."}</ListEmpty>
              )}
            </ul>
          </section>

          <section className="space-y-2">
            <h3 className="text-w-sm font-semibold text-w-strong">Who can read it</h3>
            {manage ? (
              <Segmented
                ariaLabel="Who can read it"
                value={report.visibility === "public" ? "public" : "private"}
                onChange={setVisibility}
                disabled={busy !== null}
                itemClassName="inline-flex items-center gap-1.5"
                options={[
                  { value: "private", label: <><Lock size={12} weight="bold" /> Private</> },
                  { value: "public", label: <><Globe size={12} weight="bold" /> Everyone in the org</> },
                ]}
              />
            ) : (
              <span className={PILL_NEUTRAL}>{report.visibility === "public" ? "Everyone in the org" : "Private"}</span>
            )}
            <InfoNote>
              {report.visibility === "public"
                ? "Everyone in your organization can find and read this workspace. Only the people above can change it."
                : "Only the owner, admins and the people above can open this workspace."}
            </InfoNote>
          </section>

          {!manage && (
            <p className="text-w-sm text-w-text2">
              {mine ? `${ownerName} shared this workspace with you. You ${detail.member_role === "view" ? "can view it" : "can edit it"}.` : `${ownerName} owns this workspace.`} Ask them if you need different access.
            </p>
          )}

          {error && <p role="alert" className="rounded-lg bg-w-rose px-3 py-2 text-w-sm text-w-danger">{error}</p>}
        </div>
        <footer className="flex shrink-0 items-center justify-between gap-2 border-t-2 border-w-line px-4 py-3 sm:px-5">
          <button type="button" onClick={() => copy(workspaceHref(window.location.origin, report.id))} className={cn(BTN_SECONDARY, BTN_SM, "h-8!")}>
            {copied ? <Check size={14} weight="bold" /> : <LinkIcon size={14} weight="bold" />}
            {copied ? "Link copied" : "Copy link"}
          </button>
          <div className="flex items-center gap-2">
            {!manage && mine && (
              <button type="button" disabled={busy !== null} onClick={() => void leave()} className={cn(BTN_DANGER_GHOST)}>
                <SignOut size={14} weight="bold" /> {busy === "leave" ? "Leaving" : "Leave"}
              </button>
            )}
            <button type="button" onClick={onClose} className={cn(BTN_GHOST)}>Done</button>
          </div>
        </footer>
      </motion.div>
    </motion.div>
  );
}
