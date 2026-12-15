import { Fragment, memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@astryxdesign/core/Button";
import { TextInput } from "@astryxdesign/core/TextInput";
import { Theme } from "@astryxdesign/core/theme";
import { neutralTheme } from "@astryxdesign/theme-neutral";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";

// TASK-DEV-006 후보 모델 (GA 목록)
const IMAGE_CANDIDATES = [
  "gemini-nano-banana-3",
  "gemini-nano-banana-2.1",
  "gemini-3-pro-image",
  "gemini-3.1-flash-image",
  "gemini-3.1-flash-lite-image",
];
// TASK-DEV-003 세션·Job 응답 타입
interface AttemptView {
  n: number;
  status: string;
  model: string | null;
  preset: string | null;
  started_at: string | null;
  finished_at: string | null;
  error_kind: string | null;
  error_message: string | null;
  artifact_path: string | null;
  selected: boolean;
  in_trash: boolean;
  estimated_cost_usd: number | null;
  retry_count: number;
  batch_name: string | null;
  batch_request_index: number | null;
  artifact_exists: boolean;
}

interface ThumbView {
  job_id: string;
  attempt_n: number;
  data_url: string;
}

interface ExportResult {
  copied: string[];
  skipped: string[];
}

interface JobView {
  id: string | null;
  prompt: string;
  prompt_ko: string;
  preset: string;
  output: string;
  parent_job: string | null;
  version: number | null;
  body: string;
  file_name: string;
  errors: string[];
  status: string;
  attempts: AttemptView[];
}

interface SaveEditResult {
  job: JobView;
  warning: string | null;
}

interface SessionView {
  path: string;
  manifest: unknown;
  jobs: JobView[];
  errors: string[];
  missing: string[];
}

// TASK-DEV-004 실행 엔진 타입
interface EstimateView {
  model: string;
  mode: string;
  runnable_count: number;
  skipped_count: number;
  per_job_usd: number | null;
  total_usd: number | null;
  unknown_price: boolean;
  used_usd: number;
  cap_usd: number | null;
  over_cap: boolean;
  batch_supported: boolean;
  price_basis: string;
}

interface ProgressPayload {
  run_id: string;
  job_id: string | null;
  attempt_n: number | null;
  status: string;
  retry_count: number;
  message: string;
  used_usd: number;
  max_concurrent: number;
}

interface FinishedPayload {
  run_id: string;
  status: string;
  succeeded: number;
  failed: number;
  cancelled: number;
  skipped: number;
  blocked: number;
  used_usd: number;
  max_concurrent: number;
  message: string;
}

interface AppDefaults {
  chatModel: string;
  imageModel: string;
  preset: string;
  mode: string;
}

const CHAT_CANDIDATES = [
  "gemini-4-carbon",
  "gemini-4-neon",
  "gemini-4-hydrogen",
  "gemini-3.8-flash",
  "gemini-3.6-flash",
  "gemini-3.5-flash-lite",
];

interface SessionSummary {
  path: string;
  title: string;
  updated_at: string;
  job_count: number;
  status: string;
}

interface ChatCard {
  request: string;
  style: string;
  count: string;
  preset: string;
  confirmed: string[] | null;
}

interface ChatMessage {
  id: number;
  role: string;
  text: string;
  card?: ChatCard;
}

interface AdviceTurnView {
  role: string;
  text: string;
}

interface AdviceView {
  reply: string;
  style: string;
  count: number;
  preset: string;
  ready: boolean;
}

type ThemeSetting = "system" | "light" | "dark";

// TASK-DEV-006 실측 정적 참고표 (2026-12-14 스냅샷, 응답시간은 실측 평균, 금액은 USD/1M tokens)
const CHAT_REFERENCE: Array<{ model: string; avg: string; standard: string; batch: string }> = [
  { model: "gemini-4-carbon", avg: "약 39.7초", standard: "$4.00 / $20.00", batch: "$10.00" },
  { model: "gemini-4-neon", avg: "약 33.3초", standard: "$3.00 / $15.00", batch: "$7.50" },
  { model: "gemini-4-hydrogen", avg: "약 23.0초", standard: "$1.50 / $7.50", batch: "$3.75" },
  { model: "gemini-3.8-flash", avg: "약 13.1초", standard: "$0.75→$1.50 / $3.75→$7.50", batch: "$1.875→$3.75" },
  { model: "gemini-3.6-flash", avg: "약 8.4초", standard: "$0.75→$1.50 / $3.75→$7.50", batch: "$1.875→$3.75" },
  { model: "gemini-3.5-flash-lite", avg: "약 0.8초", standard: "$0.30 / $2.50", batch: "$1.25" },
];

// TASK-DEV-006 실측 이미지 모델 참고표 (2026-12-14 스냅샷, 금액 USD/장)
const IMAGE_REFERENCE: Array<{ name: string; p1k: string; p2k: string; p4k: string; batch: string; avg: string; batchOk: string }> = [
  { name: "Nano Banana 3 (gemini-nano-banana-3)", p1k: "$0.0336", p2k: "$0.0504", p4k: "$0.113", batch: "$0.0168", avg: "10.4초", batchOk: "가능" },
  { name: "Nano Banana 2.1 (gemini-nano-banana-2.1)", p1k: "$0.0336", p2k: "$0.0504", p4k: "$0.113", batch: "$0.0168", avg: "14.1초", batchOk: "가능" },
  { name: "Nano Banana Pro (gemini-3-pro-image)", p1k: "$0.134", p2k: "$0.134", p4k: "$0.24", batch: "미확인", avg: "12.7초", batchOk: "미확인" },
  { name: "Nano Banana 2 (gemini-3.1-flash-image)", p1k: "$0.0336", p2k: "$0.0504", p4k: "$0.113", batch: "$0.0168", avg: "10.0초", batchOk: "가능" },
  { name: "Nano Banana 2 Lite (gemini-3.1-flash-lite-image)", p1k: "$0.0336", p2k: "미확인", p4k: "미확인", batch: "$0.0168", avg: "3.3초", batchOk: "가능" },
];

const PRESET_RATIOS = ["1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9"];
const PRESET_RESOLUTIONS = ["1K", "2K", "4K"];
const MEASURED_PIXELS: Record<string, string> = {
  "1:1/1K": "1024×1024",
  "1:1/2K": "2048×2048",
};

function PresetPicker({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const parts = value.split("/");
  const ratio = parts[0] ?? "1:1";
  const resolution = parts[1] ?? "1K";
  const measured = MEASURED_PIXELS[value];
  return (
    <div className="preset-picker">
      <div className="preset-row" role="group" aria-label="화소">
        <span className="preset-label" aria-hidden="true">화소</span>
        {PRESET_RESOLUTIONS.map((res) => (
          <button type="button" key={res} className={"chip" + (res === resolution ? " chip-on" : "")} aria-pressed={res === resolution} onClick={() => onChange(ratio + "/" + res)}>
            {res}
          </button>
        ))}
      </div>
      <div className="preset-row wrap" role="group" aria-label="비율">
        <span className="preset-label" aria-hidden="true">비율</span>
        {PRESET_RATIOS.map((rat) => (
          <button type="button" key={rat} className={"chip" + (rat === ratio ? " chip-on" : "")} aria-pressed={rat === ratio} onClick={() => onChange(rat + "/" + resolution)}>
            {rat}
          </button>
        ))}
      </div>
      {measured && <p className="preset-pixels">실측 픽셀 {measured}</p>}
    </div>
  );
}
// TASK-DEV-006 실측 평균 시간(초, 1K 기준)
const IMAGE_AVG_SECONDS: Record<string, number> = {
  "gemini-nano-banana-3": 10.4,
  "gemini-nano-banana-2.1": 14.1,
  "gemini-3-pro-image": 12.7,
  "gemini-3.1-flash-image": 10.0,
  "gemini-3.1-flash-lite-image": 3.3,
};

const CATEGORY_ICONS: Record<string, ReactNode> = {
  "채팅": (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z" />
    </svg>
  ),
  "갤러리": (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="3" y="3" width="18" height="18" rx="2" />
      <circle cx="9" cy="9" r="2" />
      <path d="m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21" />
    </svg>
  ),
  "생성 항목": (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M9 6h12M9 12h12M9 18h12" />
      <path d="M3.5 6h.01M3.5 12h.01M3.5 18h.01" />
    </svg>
  ),
  "설정": (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <circle cx="12" cy="12" r="3.2" />
      <path d="M12 2.8v3M12 18.2v3M2.8 12h3M18.2 12h3M5.5 5.5l2.1 2.1M16.4 16.4l2.1 2.1M18.5 5.5l-2.1 2.1M7.6 16.4l-2.1 2.1" />
    </svg>
  ),
};


const INSPECTOR_OPEN_ICON = (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <rect x="3" y="4" width="18" height="16" rx="2" />
    <path d="M15 4v16" />
    <path d="m11.5 9.5-2.5 2.5 2.5 2.5" />
  </svg>
);
const INSPECTOR_CLOSE_ICON = (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <rect x="3" y="4" width="18" height="16" rx="2" />
    <path d="M15 4v16" />
    <path d="m10 9.5 2.5 2.5-2.5 2.5" />
  </svg>
);
const TUTORIAL_CHAPTERS: Array<{ id: string; label: string }> = [
  { id: "api", label: "시작·API" },
  { id: "project", label: "프로젝트" },
  { id: "chat", label: "채팅" },
  { id: "items", label: "생성 항목" },
  { id: "execute", label: "실행" },
  { id: "gallery", label: "갤러리" },
  { id: "settings", label: "설정" },
];

const TUTORIAL_STEPS: Array<{ id: string; chapter: string; category?: string; target?: string; setup?: "createForm" | "panel"; example?: string; title: string; body: string }> = [
  { id: "api-key", chapter: "api", category: "설정", target: "api-key", title: "API 키 입력·저장", body: "Google AI API 키를 입력하고 저장합니다. 키는 화면에 표시되지 않고 Windows 자격증명 저장소에 보관됩니다." },
  { id: "api-test", chapter: "api", target: "api-key", title: "연결 테스트와 상태", body: "저장한 뒤 연결 테스트를 눌러 키가 동작하는지 확인합니다. 상태가 등록됨으로 바뀌면 채팅과 이미지 생성을 쓸 수 있습니다." },
  { id: "new-project", chapter: "project", target: "new-project", title: "새 프로젝트 버튼", body: "새 프로젝트 버튼을 누르면 프로젝트를 만들 폼이 열립니다. 프로젝트마다 항목·이미지·채팅이 따로 저장됩니다." },
  { id: "create-form", chapter: "project", target: "create-form", setup: "createForm", title: "폴더와 이름 입력", body: "폴더 선택으로 폴더를 고르고 프로젝트 이름을 입력한 뒤 새 프로젝트 만들기를 누릅니다. 선택한 폴더 안에 프로젝트 폴더가 만들어집니다." },
  { id: "project-switch", chapter: "project", target: "project-select", title: "프로젝트 전환·새로고침", body: "상단 목록에서 프로젝트를 바꿀 수 있습니다. 새로고침은 폴더에서 항목과 채팅을 다시 읽습니다." },
  { id: "folder-open", chapter: "project", target: "folder-open", title: "폴더 열기", body: "폴더 아이콘을 누르면 현재 프로젝트 폴더를 탐색기에서 엽니다. 경로는 읽기 전용으로 표시되며 직접 입력하지 않습니다." },
  { id: "project-delete", chapter: "project", target: "project-delete", title: "프로젝트 삭제", body: "프로젝트 삭제는 확인을 거친 뒤 이 프로젝트 폴더 안의 데이터만 지웁니다. 폴더 밖으로 옮긴 자료는 그대로 남습니다." },
  { id: "chat-input", chapter: "chat", category: "채팅", target: "chat-input", title: "요청 입력", body: "원하는 이미지를 말로 적습니다. Enter로 보내고 줄바꿈은 Shift+Enter입니다. 이전 대화는 이 프로젝트에 그대로 남습니다." },
  { id: "chat-model", chapter: "chat", target: "chat-model", title: "채팅 모델 선택", body: "입력창 왼쪽 아래에서 답변을 만들 채팅 모델을 고릅니다. 설정의 기본 채팅 모델과 별도로 이 대화에서 쓸 모델입니다." },
  { id: "chat-send", chapter: "chat", target: "chat-send", title: "보내기와 AI 응답", body: "보내기를 누르면 AI가 부족한 부분을 물어보거나 초안을 제안합니다. 응답 중에는 보내기 버튼이 응답 중으로 바뀝니다." },
  { id: "advice-card", chapter: "chat", target: "advice-card", example: "adviceCard", title: "초안 카드", body: "제안이 오면 공통 스타일과 항목 설명이 담긴 초안 카드가 나타납니다. 카드의 문구는 그대로 항목이 되거나 다듬어 쓸 수 있습니다." },
  { id: "prompt-gen", chapter: "chat", target: "prompt-gen-btn", example: "adviceCard", title: "개수와 프롬프트 생성", body: "카드에서 개수와 화소·비율을 고르고 프롬프트 생성을 누릅니다. 이미지 설명과 영문 프롬프트가 생성 항목으로 만들어집니다." },
  { id: "items-table", chapter: "items", category: "생성 항목", target: "items-table", title: "생성 항목 표", body: "표에는 선택, 상태, 이미지 설명, 규격, 모델, 시도 횟수가 보입니다. 행을 클릭하면 펼침 상세와 상세 패널 대상이 함께 바뀝니다." },
  { id: "select-all", chapter: "items", target: "exec-select-all", title: "선택과 일괄 선택", body: "체크박스는 실행에 포함할 항목을 고릅니다. 완료된 항목은 다시 만들지 않아 선택할 수 없습니다. 전체 선택 버튼은 선택과 해제를 하나로 토글합니다." },
  { id: "row-expand", chapter: "items", target: "row-expand", title: "항목 펼치기", body: "행의 펼치기 버튼이나 행 자체를 클릭하면 이미지 설명과 영문 프롬프트, 상태와 시도 이력을 볼 수 있습니다." },
  { id: "panel-open", chapter: "items", target: "row-panel", title: "상세 패널 열기·접기", body: "행 오른쪽 아이콘 버튼으로 상세 패널을 엽니다. 패널을 접으면 오른쪽 아이콘 레일이 남아 같은 자리에서 다시 열 수 있습니다." },
  { id: "panel-edit", chapter: "items", target: "panel-edit", setup: "panel", title: "설명 편집과 재생성", body: "패널에서 이미지 설명을 눌러 편집하면 영문 프롬프트도 다시 번역해 저장합니다. 재생성은 새 항목을 만들어 바로 실행합니다." },
  { id: "panel-actions", chapter: "items", target: "panel-history", title: "시도 이력과 정리", body: "생성 시도 이력에서는 크게 보기로 확인하고, 대표로 선택해 갤러리 대표 이미지를 고르며, 휴지통으로 이동하거나 영구 삭제할 수 있습니다." },
  { id: "exec-mode", chapter: "execute", category: "생성 항목", target: "exec-mode", title: "실행 방식", body: "바로 생성은 즉시 만들고 Batch 모드는 한 번에 맡긴 뒤 완료되면 받아옵니다. Batch는 시간이 더 걸릴 수 있습니다." },
  { id: "exec-model", chapter: "execute", target: "exec-model", title: "이미지 모델과 가격", body: "이미지 모델마다 장당 가격이 함께 표시됩니다. Batch 가격은 모델에 따라 달라질 수 있습니다." },
  { id: "exec-concurrency", chapter: "execute", target: "exec-concurrency", title: "동시에 만들 이미지 수", body: "선택 개수가 바뀌면 동시 개수도 자동으로 맞춰집니다. 직접 고치면 다음에 선택을 바꿀 때까지 그 값을 유지합니다." },
  { id: "exec-cap", chapter: "execute", target: "exec-cap", title: "비용 상한", body: "비용 상한 사용을 켜고 금액을 입력하면 누적 사용량과 예상 금액이 상한을 넘을 때 실행을 막습니다. 상한은 이 프로젝트에 저장됩니다." },
  { id: "exec-estimate", chapter: "execute", target: "exec-estimate-btn", title: "견적 확인", body: "견적 확인을 누르면 모델, 방식, 대상, 예상 금액, 누적 사용량, 예상 소요시간이 표시됩니다. 금액이 상한을 넘으면 실행할 수 없습니다." },
  { id: "exec-run", chapter: "execute", target: "exec-run", title: "실행과 종료 요약", body: "견적을 확인한 뒤 실행합니다. 실행 중에는 취소/중단할 수 있고, 실패 항목 재시도는 실패한 것만 다시 실행합니다. 끝나면 성공·실패·사용 금액 요약이 표시됩니다." },
  { id: "gallery-open", chapter: "gallery", category: "갤러리", target: "gallery-frame", title: "갤러리 크게 보기", body: "갤러리에서는 완성된 이미지들을 모아 봅니다. 이미지를 클릭하면 크게 볼 수 있습니다." },
  { id: "gallery-filter", chapter: "gallery", target: "gallery-filters", title: "필터와 검색", body: "전체·선택·실패·대기·휴지통 필터로 보고 싶은 이미지를 좁히고, 번호나 이미지 설명으로 검색할 수 있습니다." },
  { id: "gallery-tools", chapter: "gallery", target: "gallery-tools", title: "크기·정렬·선택 모드", body: "썸네일 크기와 정렬을 바꾸고, 선택 모드를 켜면 이미지 클릭이 선택 토글로 동작합니다. 선택 체크박스도 함께 커집니다." },
  { id: "gallery-export", chapter: "gallery", target: "gallery-export", title: "저장 경로와 내보내기", body: "저장 경로 선택으로 복사할 폴더를 고르면 선택한 이미지들이 그 폴더로 복사됩니다. 경로는 직접 입력하지 않습니다." },
  { id: "gallery-detail", chapter: "gallery", target: "gallery-detail", title: "선택됨과 상세 패널", body: "대표로 선택한 이미지는 선택됨으로 표시됩니다. 카드 아래 아이콘 버튼으로 상세 패널을 열고, 이미지 우클릭 메뉴에서도 경로 복사와 탐색기 열기를 할 수 있습니다." },
  { id: "settings-defaults", chapter: "settings", category: "설정", target: "settings-defaults", title: "기본값", body: "기본 채팅 모델, 기본 이미지 모델, 기본 규격, 기본 실행 방식을 정합니다. 새 프로젝트를 만들 때 이 값이 초기값으로 들어갑니다." },
  { id: "settings-display", chapter: "settings", target: "settings-display", title: "화면 테마와 글자 크기", body: "라이트·다크 테마와 글자 크기를 바꿉니다. 글자 크기는 모든 화면에 함께 적용됩니다." },
  { id: "settings-reference", chapter: "settings", target: "settings-reference", title: "모델 참고 정보", body: "모델별 가격과 평균 생성 시간을 참고표로 볼 수 있습니다. 실제 요금은 모델과 해상도에 따라 달라집니다." },
  { id: "settings-about", chapter: "settings", target: "settings-about", title: "앱 정보와 다시 보기", body: "앱 버전과 설치 안내를 확인합니다. 이 튜토리얼은 바로 아래 목록에서 전체 또는 원하는 챕터만 골라 다시 볼 수 있습니다." },
];

const IMAGE_PRICE_HINT: Record<string, string> = {
  "gemini-nano-banana-3": "1K $0.0336",
  "gemini-nano-banana-2.1": "1K $0.0336",
  "gemini-3-pro-image": "1K/2K $0.134, Batch 가격 미검증",
  "gemini-3.1-flash-image": "1K $0.0336, Batch $0.0168",
  "gemini-3.1-flash-lite-image": "1K $0.0336, Batch $0.0168",
};

function clampFontPt(value: number): number {
  if (!Number.isFinite(value)) {
    return 12;
  }
  return Math.min(18, Math.max(10, Math.round(value)));
}

function modeLabel(mode: string): string {
  return mode === "batch" ? "Batch 모드" : "바로 생성";
}

function formatDuration(totalSeconds: number): string {
  if (totalSeconds < 60) {
    return Math.round(totalSeconds) + "초";
  }
  return (totalSeconds / 60).toFixed(1) + "분";
}

function estimateTimeText(est: EstimateView, execConcurrency: string): string {
  if (est.mode === "batch") {
    return "제출 후 완료까지 약 4~6분 (실측 참고값)";
  }
  const avg = IMAGE_AVG_SECONDS[est.model];
  if (!avg) {
    return "모델 실측 시간 미확인";
  }
  const conc = Math.max(1, Number(execConcurrency) || 1);
  const rounds = Math.max(1, Math.ceil(est.runnable_count / conc));
  return (
    "약 " + formatDuration(rounds * avg * 0.8) + "~" + formatDuration(rounds * avg * 1.2) +
    " (장당 평균 " + avg + "초 × " + est.runnable_count + "장 ÷ 동시성 " + conc + ")"
  );
}

function thumbKeyOf(jobId: string, attemptN: number): string {
  return jobId + ":" + attemptN;
}

function errorKindLabel(kind: string | null): string {
  const labels: Record<string, string> = {
    policy: "정책 거부",
    rate_limit: "사용량 제한",
    server: "서버 오류",
    timeout: "시간 초과",
    network: "네트워크 오류",
    auth: "인증 오류",
    invalid: "요청 오류",
    cap: "호출 상한",
    transient: "일시적 오류",
    permanent: "영구 오류",
  };
  return kind ? labels[kind] ?? kind : "실패";
}

function displayAttemptFor(job: JobView, trashFilter: boolean): AttemptView | null {
  const candidates = job.attempts.filter(
    (attempt) => attempt.status === "succeeded" && (trashFilter ? attempt.in_trash : !attempt.in_trash),
  );
  return candidates[candidates.length - 1] ?? null;
}

function isCompletedJob(job: JobView): boolean {
  return displayAttemptFor(job, false) !== null;
}

function descOf(job: JobView): string {
  return job.prompt_ko && job.prompt_ko.trim() ? job.prompt_ko : job.prompt;
}

function statusText(status: string): string {
  const labels: Record<string, string> = {
    pending: "대기",
    queued: "실행 대기",
    running: "실행 중",
    retrying: "재시도 중",
    succeeded: "완료",
    failed: "실패",
    cancelled: "취소됨",
    interrupted: "중단됨",
    missing: "파일 없음",
    blocked: "상한 대기",
  };
  return labels[status] ?? status;
}

function jobStatusTextFor(job: JobView, liveStatus: string | undefined): string {
  const status = liveStatus ?? job.status;
  const latest = job.attempts[job.attempts.length - 1];
  const attemptText = latest ? " a" + latest.n : "";
  const retryText = latest && latest.retry_count > 0 ? " 재시도 " + latest.retry_count : "";
  return statusText(status) + attemptText + retryText;
}

function sameStringArray(a: string[], b: string[]): boolean {
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) {
      return false;
    }
  }
  return true;
}

function sameAttemptView(a: AttemptView, b: AttemptView): boolean {
  return (
    a.n === b.n &&
    a.status === b.status &&
    a.model === b.model &&
    a.preset === b.preset &&
    a.started_at === b.started_at &&
    a.finished_at === b.finished_at &&
    a.error_kind === b.error_kind &&
    a.error_message === b.error_message &&
    a.artifact_path === b.artifact_path &&
    a.selected === b.selected &&
    a.in_trash === b.in_trash &&
    a.estimated_cost_usd === b.estimated_cost_usd &&
    a.retry_count === b.retry_count &&
    a.batch_name === b.batch_name &&
    a.batch_request_index === b.batch_request_index &&
    a.artifact_exists === b.artifact_exists
  );
}

function sameJobView(a: JobView, b: JobView): boolean {
  if (
    a.id !== b.id ||
    a.prompt !== b.prompt ||
    a.prompt_ko !== b.prompt_ko ||
    a.preset !== b.preset ||
    a.output !== b.output ||
    a.parent_job !== b.parent_job ||
    a.version !== b.version ||
    a.body !== b.body ||
    a.file_name !== b.file_name ||
    a.status !== b.status ||
    a.attempts.length !== b.attempts.length ||
    !sameStringArray(a.errors, b.errors)
  ) {
    return false;
  }
  for (let i = 0; i < a.attempts.length; i += 1) {
    if (!sameAttemptView(a.attempts[i], b.attempts[i])) {
      return false;
    }
  }
  return true;
}

function mergeUnchangedJobs(prev: JobView[], next: JobView[]): JobView[] {
  if (prev.length === 0) {
    return next;
  }
  const byFile = new Map<string, JobView>();
  for (const job of prev) {
    byFile.set(job.file_name, job);
  }
  let allSame = prev.length === next.length;
  const merged = next.map((job, idx) => {
    const existing = byFile.get(job.file_name);
    if (existing && sameJobView(existing, job)) {
      if (allSame && prev[idx] !== existing) {
        allSame = false;
      }
      return existing;
    }
    allSame = false;
    return job;
  });
  return allSame ? prev : merged;
}

function jobErrorsDisabled(job: JobView): boolean {
  return job.errors.length > 0 || job.id === null;
}

interface ChatComposerActions {
  setChatModel: (model: string) => void;
  sendChatRequest: (rawText: string, onAccepted: () => void) => Promise<void>;
}

interface ChatComposerProps {
  sessionPath: string;
  draftResetSeq: number;
  isChatActive: boolean;
  chatModel: string;
  chatBusy: boolean;
  actionsRef: RefObject<ChatComposerActions>;
}

// 채팅 입력 상태를 로컬로 격리해 타이핑 시 숨겨진 대량 표·갤러리 재렌더를 차단함
const ChatComposer = memo(function ChatComposer({
  sessionPath,
  draftResetSeq,
  isChatActive,
  chatModel,
  chatBusy,
  actionsRef,
}: ChatComposerProps) {
  const [chatInput, setChatInput] = useState(() =>
    sessionPath ? (localStorage.getItem("chat-input:" + sessionPath) ?? "") : "",
  );
  const [prevSessionPath, setPrevSessionPath] = useState(sessionPath);
  const [prevResetSeq, setPrevResetSeq] = useState(draftResetSeq);
  const chatTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const activeSessionRef = useRef(sessionPath);

  if (sessionPath !== prevSessionPath || draftResetSeq !== prevResetSeq) {
    setPrevSessionPath(sessionPath);
    setPrevResetSeq(draftResetSeq);
    setChatInput(sessionPath ? (localStorage.getItem("chat-input:" + sessionPath) ?? "") : "");
  }

  useLayoutEffect(() => {
    activeSessionRef.current = sessionPath;
  }, [sessionPath]);

  useEffect(() => {
    const el = chatTextareaRef.current;
    if (!el || el.scrollHeight === 0) {
      return;
    }
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 180) + "px";
  }, [chatInput, isChatActive]);

  function handleInputChange(nextValue: string) {
    setChatInput(nextValue);
    if (sessionPath) {
      localStorage.setItem("chat-input:" + sessionPath, nextValue);
    }
  }

  function triggerSend() {
    const originPath = sessionPath;
    void actionsRef.current.sendChatRequest(chatInput, () => {
      if (originPath) {
        localStorage.setItem("chat-input:" + originPath, "");
      }
      if (activeSessionRef.current === originPath) {
        setChatInput("");
      }
    });
  }

  return (
    <div className="chat-composer">
      <textarea
        ref={chatTextareaRef}
        data-tutorial="chat-input"
        aria-label="요청"
        rows={3}
        value={chatInput}
        placeholder="이미지 설명을 입력하세요. AI가 부족한 정보를 질문하거나 초안을 제안합니다"
        onChange={(event) => handleInputChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            triggerSend();
          }
        }}
      />
      <div className="composer-bar">
        <label className="composer-model" data-tutorial="chat-model">
          <select
            aria-label="채팅 모델"
            value={chatModel}
            disabled={chatBusy}
            onChange={(event) => actionsRef.current.setChatModel(event.target.value)}
          >
            {CHAT_CANDIDATES.map((model) => (
              <option key={model} value={model}>{model}</option>
            ))}
          </select>
        </label>
        <span data-tutorial="chat-send">
          <Button
            label={chatBusy ? "응답 중" : "보내기"}
            variant="primary"
            isDisabled={!chatInput.trim() || !sessionPath || chatBusy}
            onClick={triggerSend}
          />
        </span>
      </div>
    </div>
  );
});

interface GallerySectionActions {
  setGalleryFilter: (label: string) => void;
  setGalleryQuery: (value: string) => void;
  setGallerySize: (value: "small" | "normal" | "large") => void;
  setGallerySort: (value: "item" | "recent") => void;
  toggleGallerySelectMode: () => void;
  pickExportFolder: () => Promise<void>;
  runExport: () => Promise<void>;
  toggleAttemptSelected: (jobId: string, attemptN: number, selected: boolean) => Promise<void>;
  openLightbox: (job: JobView, attempt: AttemptView | null, opener?: HTMLElement) => Promise<void>;
  handleGalleryFrameKey: (event: { key: string; preventDefault: () => void }, job: JobView, disp: AttemptView | null) => void;
  openContextMenu: (event: { clientX: number; clientY: number; preventDefault: () => void }, job: JobView, attempt: AttemptView | null) => void;
  inspectJob: (job: JobView, attemptN?: number, opener?: HTMLElement) => void;
}

interface GallerySectionProps {
  visible: boolean;
  sessionPath: string;
  galleryFilter: string;
  galleryQuery: string;
  gallerySize: "small" | "normal" | "large";
  gallerySort: "item" | "recent";
  gallerySelectMode: boolean;
  exportDir: string;
  selectedAttemptCount: number;
  galleryJobs: JobView[];
  thumbs: Record<string, string>;
  jobStatus: Record<string, string>;
  inspectorOpen: boolean;
  galleryLogLast: string;
  frameRefs: RefObject<Record<string, HTMLButtonElement | null>>;
  actionsRef: RefObject<GallerySectionActions>;
}

interface GalleryFrameProps {
  job: JobView;
  trashFilter: boolean;
  thumb: string | undefined;
  liveStatus: string | undefined;
  gallerySelectMode: boolean;
  inspectorOpen: boolean;
  frameRefs: RefObject<Record<string, HTMLButtonElement | null>>;
  actionsRef: RefObject<GallerySectionActions>;
}

const GalleryFrame = memo(function GalleryFrame({
  job,
  trashFilter,
  thumb,
  liveStatus,
  gallerySelectMode,
  inspectorOpen,
  frameRefs,
  actionsRef,
}: GalleryFrameProps) {
  const disp = displayAttemptFor(job, trashFilter);
  return (
    <div className={"frame" + (disp?.selected ? " selected-mark" : "") + (gallerySelectMode ? " select-mode" : "")}>
      <div className="frame-head">
        <label className="exec-check">
          <input
            type="checkbox"
            aria-label={(job.id ?? job.file_name) + " 선택"}
            checked={!!disp?.selected}
            disabled={!disp}
            onChange={(event) => {
              if (job.id && disp) {
                void actionsRef.current.toggleAttemptSelected(job.id, disp.n, event.target.checked);
              }
            }}
          />
          선택
        </label>
        <span className="job-status">{disp && !disp.artifact_exists ? "파일 없음" : jobStatusTextFor(job, liveStatus)}</span>
      </div>
      <button type="button" className="frame-main" data-tutorial="gallery-frame" ref={(el) => { frameRefs.current[job.file_name] = el; }} aria-label={gallerySelectMode ? (job.id ?? job.file_name) + " 선택 토글" : (job.id ?? job.file_name) + " 크게 보기"} onClick={(event) => { if (gallerySelectMode) { if (job.id && disp) { void actionsRef.current.toggleAttemptSelected(job.id, disp.n, !disp.selected); } } else { void actionsRef.current.openLightbox(job, disp, event.currentTarget); } }} onKeyDown={(event) => actionsRef.current.handleGalleryFrameKey(event, job, disp)} onContextMenu={(event) => actionsRef.current.openContextMenu(event, job, disp)}>
        {disp && thumb ? (
          <img src={thumb} alt={job.id ?? ""} />
        ) : disp && !disp.artifact_exists ? (
          <span className="frame-placeholder missing">파일 없음</span>
        ) : (
          <span className="frame-placeholder">{statusText(job.status)}</span>
        )}
      </button>
      <p className="frame-caption">
        {job.id ?? job.file_name} {disp ? "생성 시도 " + disp.n + " " + statusText(disp.status) : statusText(job.status)}
        {disp?.selected ? " · 선택됨" : ""}
      </p>
      <button type="button" className="frame-detail-btn" data-tutorial="gallery-detail" aria-label={(job.id ?? job.file_name) + " 상세 패널 열기"} title={(job.id ?? job.file_name) + " 상세 패널 열기"} aria-expanded={inspectorOpen} onClick={(event) => actionsRef.current.inspectJob(job, disp?.n, event.currentTarget)}>{INSPECTOR_OPEN_ICON}</button>
    </div>
  );
});

const GallerySection = memo(function GallerySection({
  visible,
  sessionPath,
  galleryFilter,
  galleryQuery,
  gallerySize,
  gallerySort,
  gallerySelectMode,
  exportDir,
  selectedAttemptCount,
  galleryJobs,
  thumbs,
  jobStatus,
  inspectorOpen,
  galleryLogLast,
  frameRefs,
  actionsRef,
}: GallerySectionProps) {
  const trashFilter = galleryFilter === "휴지통";
  return (
    <section className={"category-page" + (visible ? "" : " hidden")} aria-label="갤러리">
      <section className="gallery-panel">
        <div className="gallery-toolbar" data-tutorial="gallery-filters">
          {["전체", "선택", "실패", "대기", "휴지통"].map((label) => (
            <Button key={label} label={label} variant={galleryFilter === label ? "primary" : "secondary"} onClick={() => actionsRef.current.setGalleryFilter(label)} />
          ))}
          <TextInput label="검색" value={galleryQuery} onChange={(value) => actionsRef.current.setGalleryQuery(value)} placeholder="생성 항목 번호 또는 이미지 설명" />
        </div>
        <div className="row gallery-controls" data-tutorial="gallery-tools">
          <span className="inspector-info">썸네일 크기</span>
          {([["small", "작게"], ["normal", "보통"], ["large", "크게"]] as const).map(([value, label]) => (
            <button type="button" key={value} className={"chip" + (gallerySize === value ? " chip-on" : "")} aria-pressed={gallerySize === value} aria-label={"썸네일 크기 " + label} onClick={() => { actionsRef.current.setGallerySize(value); localStorage.setItem("app-gallery-size", value); }}>{label}</button>
          ))}
          <span className="inspector-info">정렬</span>
          {([["item", "항목순"], ["recent", "최신순"]] as const).map(([value, label]) => (
            <button type="button" key={value} className={"chip" + (gallerySort === value ? " chip-on" : "")} aria-pressed={gallerySort === value} aria-label={"정렬 " + label} onClick={() => { actionsRef.current.setGallerySort(value); localStorage.setItem("app-gallery-sort", value); }}>{label}</button>
          ))}
          <button type="button" className={"chip" + (gallerySelectMode ? " chip-on" : "")} aria-pressed={gallerySelectMode} aria-label="선택 모드" onClick={() => actionsRef.current.toggleGallerySelectMode()}>선택 모드</button>
        </div>
        <div className="row" data-tutorial="gallery-export">
          <div className="export-path">
            <span className="field-label">저장 경로</span>
            <span className="path-readonly" title={exportDir || undefined}>{exportDir || "선택되지 않음"}</span>
          </div>
          <Button label="저장 경로 선택" variant="secondary" onClick={() => void actionsRef.current.pickExportFolder()} />
          <Button label="내보내기" variant="primary" isDisabled={!sessionPath || !exportDir} onClick={() => void actionsRef.current.runExport()} />
        </div>
        <p className="description">
          선택 {selectedAttemptCount}건 · 표시 {galleryJobs.length}개 생성 항목
        </p>
        <div className={"contact-grid gallery-size-" + gallerySize}>
          {galleryJobs.map((job) => {
            const disp = displayAttemptFor(job, trashFilter);
            const thumb = disp && job.id ? thumbs[thumbKeyOf(job.id, disp.n)] : undefined;
            const liveStatus = job.id ? jobStatus[job.id] : undefined;
            return (
              <GalleryFrame
                key={job.file_name}
                job={job}
                trashFilter={trashFilter}
                thumb={thumb}
                liveStatus={liveStatus}
                gallerySelectMode={gallerySelectMode}
                inspectorOpen={inspectorOpen}
                frameRefs={frameRefs}
                actionsRef={actionsRef}
              />
            );
          })}
          {galleryJobs.length === 0 && <p className="description">표시할 생성 항목이 없습니다</p>}
        </div>
        <p className="status-line" role="status">{galleryLogLast}</p>
      </section>
    </section>
  );
});

interface ItemsSectionActions {
  syncPanelTarget: (job: JobView, attemptN?: number, loadPreview?: boolean) => void;
  setExpandedJob: (fileName: string) => void;
  toggleJob: (id: string, checked: boolean) => void;
  inspectJob: (job: JobView, attemptN?: number, opener?: HTMLElement) => void;
  toggleSelectAllJobs: () => void;
  setExecModeAndResetEstimate: (mode: string) => void;
  setExecModelAndResetEstimate: (model: string) => void;
  setExecConcurrency: (value: string) => void;
  setCapEnabledAndResetEstimate: (enabled: boolean) => void;
  setCapInputAndResetEstimate: (value: string) => void;
  retryFailedItems: () => void;
  requestEstimate: () => Promise<void>;
  startExecution: () => Promise<void>;
  cancelExecution: () => Promise<void>;
}

interface ItemsSectionProps {
  visible: boolean;
  sessionPath: string;
  jobs: JobView[];
  missingFiles: string[];
  sessionErrors: string[];
  jobStatus: Record<string, string>;
  thumbs: Record<string, string>;
  expandedJob: string;
  inspectJobId: string;
  selectedJobsCount: number;
  selectedJobSet: Set<string>;
  allSelectableSelected: boolean;
  selectableJobCount: number;
  inspectorOpen: boolean;
  execBusy: boolean;
  execMode: string;
  execModel: string;
  execConcurrency: string;
  capEnabled: boolean;
  capInput: string;
  estimate: EstimateView | null;
  runId: string | null;
  finishSummary: FinishedPayload | null;
  execLogLast: string;
  actionsRef: RefObject<ItemsSectionActions>;
}

interface ItemRowProps {
  job: JobView;
  liveStatus: string | undefined;
  thumbUrl: string | undefined;
  expanded: boolean;
  inspected: boolean;
  selected: boolean;
  inspectorOpen: boolean;
  actionsRef: RefObject<ItemsSectionActions>;
}

const ItemRow = memo(function ItemRow({
  job,
  liveStatus,
  thumbUrl,
  expanded,
  inspected,
  selected,
  inspectorOpen,
  actionsRef,
}: ItemRowProps) {
  const running = liveStatus === "running" || liveStatus === "retrying" || liveStatus === "queued";
  const latest = job.attempts[job.attempts.length - 1];
  const dispAtt = displayAttemptFor(job, false);
  const desc = descOf(job);
  const completed = dispAtt !== null;
  const toggleExpanded = () => {
    actionsRef.current.syncPanelTarget(job, undefined, inspectorOpen);
    actionsRef.current.setExpandedJob(expanded ? "" : job.file_name);
  };
  return (
    <Fragment>
      <tr data-tutorial="row-expand" onClick={toggleExpanded} className={inspected ? "row-inspected" : undefined}>
        <td className="select-cell" onClick={(event) => event.stopPropagation()}>
          <label className={"select-zone" + (completed ? " select-zone-done" : "")} title={completed ? "완료된 항목은 다시 만들지 않습니다" : undefined}>
            <input
              type="checkbox"
              aria-label={(job.id ?? job.file_name) + (completed ? " 실행 포함 (완료되어 선택할 수 없음)" : " 실행 포함")}
              checked={!completed && selected}
              disabled={completed || jobErrorsDisabled(job)}
              onChange={(event) => {
                if (job.id) {
                  actionsRef.current.toggleJob(job.id, event.target.checked);
                }
              }}
            />
          </label>
        </td>
        <td>
          <span>{jobStatusTextFor(job, liveStatus)}</span>
          {running && (
            <span className="row-progress" role="progressbar" aria-label={(job.id ?? job.file_name) + " 진행 중"} aria-valuetext={statusText(liveStatus ?? job.status)}>
              <span className="row-progress-fill" />
            </span>
          )}
        </td>
        <td title={desc}>
          <div className="prompt-cell">
            <button
              type="button"
              className="row-expand-btn"
              aria-expanded={expanded}
              aria-label={(job.id ?? job.file_name) + (expanded ? " 상세 접기" : " 상세 펼치기")}
              onClick={(event) => {
                event.stopPropagation();
                toggleExpanded();
              }}
            >
              {expanded ? "접기" : "펼치기"}
            </button>
            {thumbUrl && <img className="row-thumb" src={thumbUrl} alt="" />}
            <span className="prompt-cell-text">
              <span className="prompt-desc">{desc || "(빈 이미지 설명)"}</span>
              {job.errors.length > 0 && <span className="job-errors prompt-errors">{job.errors.join(" | ")}</span>}
            </span>
          </div>
        </td>
        <td>{job.preset}</td>
        <td className="col-model">{latest?.model ?? "-"}</td>
        <td className="col-attempts">{job.attempts.length}회</td>
        <td onClick={(event) => event.stopPropagation()}>
          <button type="button" className="row-open-btn" data-tutorial="row-panel" aria-label={(job.id ?? job.file_name) + " 상세 패널 열기"} title={(job.id ?? job.file_name) + " 상세 패널 열기"} aria-expanded={inspectorOpen} onClick={(event) => actionsRef.current.inspectJob(job, undefined, event.currentTarget)}>{INSPECTOR_OPEN_ICON}</button>
        </td>
      </tr>
      {expanded && (
        <tr className="item-detail-row">
          <td colSpan={7}>
            <div className="detail-blocks">
              <section className="detail-block">
                <h4>이미지 설명</h4>
                <p>{desc || "(빈 이미지 설명)"}</p>
              </section>
              <section className="detail-block detail-block-en">
                <h4>영문 프롬프트</h4>
                <p>{job.prompt}</p>
              </section>
              <dl className="detail-meta">
                <div>
                  <dt>상태</dt>
                  <dd>{jobStatusTextFor(job, liveStatus)}</dd>
                </div>
                <div>
                  <dt>모델</dt>
                  <dd>{latest?.model ?? "-"}</dd>
                </div>
                <div>
                  <dt>규격</dt>
                  <dd>{job.preset}</dd>
                </div>
                <div>
                  <dt>시도 이력</dt>
                  <dd>
                    {job.attempts.length === 0
                      ? "없음"
                      : job.attempts.map((attempt) => "생성 시도 " + attempt.n + " " + statusText(attempt.status) + (attempt.retry_count > 0 ? " (재시도 " + attempt.retry_count + ")" : "")).join(", ")}
                  </dd>
                </div>
              </dl>
              {latest?.error_message && (
                <p className="error">{errorKindLabel(latest.error_kind)}: {latest.error_message}</p>
              )}
              {job.errors.length > 0 && <p className="job-errors">{job.errors.join(" | ")}</p>}
            </div>
          </td>
        </tr>
      )}
    </Fragment>
  );
});

const ItemsSection = memo(function ItemsSection({
  visible,
  sessionPath,
  jobs,
  missingFiles,
  sessionErrors,
  jobStatus,
  thumbs,
  expandedJob,
  inspectJobId,
  selectedJobsCount,
  selectedJobSet,
  allSelectableSelected,
  selectableJobCount,
  inspectorOpen,
  execBusy,
  execMode,
  execModel,
  execConcurrency,
  capEnabled,
  capInput,
  estimate,
  runId,
  finishSummary,
  execLogLast,
  actionsRef,
}: ItemsSectionProps) {
  return (
    <section className={"category-page" + (visible ? "" : " hidden")} aria-label="생성 항목">
      <div className="items-scroll">
        {missingFiles.length > 0 && <p className="error">파일 없음: {missingFiles.join(", ")}</p>}
        {sessionErrors.length > 0 && <p className="error">검증 오류: {sessionErrors.join(" | ")}</p>}
        <table className="items-table">
          <thead data-tutorial="items-table">
            <tr>
              <th>선택</th>
              <th>상태</th>
              <th>이미지 설명</th>
              <th>규격</th>
              <th className="col-model">모델</th>
              <th className="col-attempts">시도 횟수</th>
              <th>상세 패널</th>
            </tr>
          </thead>
          <tbody>
            {jobs.map((job) => {
              const liveStatus = job.id ? jobStatus[job.id] : undefined;
              const dispAtt = displayAttemptFor(job, false);
              const thumbUrl = dispAtt && job.id ? thumbs[thumbKeyOf(job.id, dispAtt.n)] : undefined;
              return (
                <ItemRow
                  key={job.file_name}
                  job={job}
                  liveStatus={liveStatus}
                  thumbUrl={thumbUrl}
                  expanded={expandedJob === job.file_name}
                  inspected={job.id !== null && job.id === inspectJobId}
                  selected={job.id !== null && selectedJobSet.has(job.id)}
                  inspectorOpen={inspectorOpen}
                  actionsRef={actionsRef}
                />
              );
            })}
            {jobs.length === 0 && (
              <tr>
                <td colSpan={7}>생성 항목이 없습니다</td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="exec-bar">
        <div className="row selected-row">
          <p className="inspector-info">선택 {selectedJobsCount}개</p>
          <span data-tutorial="exec-select-all"><Button label={allSelectableSelected ? "전체 해제" : "전체 선택"} variant="secondary" isDisabled={execBusy || !sessionPath || selectableJobCount === 0} onClick={() => actionsRef.current.toggleSelectAllJobs()} /></span>
        </div>
        <div className="exec-fields">
          <label className="exec-field" data-tutorial="exec-mode">
            <span>실행 방식</span>
            <select aria-label="실행 방식" value={execMode} onChange={(event) => actionsRef.current.setExecModeAndResetEstimate(event.target.value)}>
              <option value="parallel">바로 생성</option>
              <option value="batch">Batch 모드</option>
            </select>
            {execMode === "batch" && <p className="field-help">Batch 모드: 한 번에 맡기고 완료되면 받아옵니다. 시간이 더 걸릴 수 있습니다.</p>}
          </label>
          <label className="exec-field" data-tutorial="exec-model">
            <span>이미지 모델</span>
            <select aria-label="이미지 모델" value={execModel} onChange={(event) => actionsRef.current.setExecModelAndResetEstimate(event.target.value)}>
              {IMAGE_CANDIDATES.map((model) => (
                <option key={model} value={model}>
                  {model} ({IMAGE_PRICE_HINT[model] ?? "가격 미검증"})
                </option>
              ))}
            </select>
          </label>
          <span data-tutorial="exec-concurrency"><TextInput label="동시에 만들 이미지 수" value={execConcurrency} onChange={(value) => actionsRef.current.setExecConcurrency(value)} placeholder="3" /></span>
        </div>
        <div className="exec-fields cap-row">
          <label className="exec-check" data-tutorial="exec-cap">
            <input
              type="checkbox"
              aria-label="비용 상한 사용"
              checked={capEnabled}
              disabled={execBusy}
              onChange={(event) => actionsRef.current.setCapEnabledAndResetEstimate(event.target.checked)}
            />
            비용 상한 사용
          </label>
          <label className="exec-field">
            <span>비용 상한 금액(USD)</span>
            <input
              aria-label="비용 상한 금액(USD)"
              inputMode="decimal"
              value={capInput}
              disabled={execBusy}
              placeholder="예: 0.50"
              onChange={(event) => actionsRef.current.setCapInputAndResetEstimate(event.target.value)}
            />
          </label>
        </div>
        {capEnabled && (
          <p className="field-help">누적 사용량과 예상 금액이 상한을 넘으면 실행을 막습니다. 상한은 이 프로젝트에 저장됩니다</p>
        )}
        <div className="row exec-actions">
          <span className="exec-actions-left"><Button label="실패 항목 재시도" variant="secondary" isDisabled={execBusy || !sessionPath} onClick={() => actionsRef.current.retryFailedItems()} />
          </span><span className="exec-actions-right"><span data-tutorial="exec-estimate-btn"><Button label="견적 확인" variant="secondary" isDisabled={execBusy || !sessionPath || selectedJobsCount === 0} onClick={() => void actionsRef.current.requestEstimate()} /></span>
          <span data-tutorial="exec-run"><Button label="실행" variant="primary" isDisabled={execBusy || !estimate || estimate.over_cap || (execMode === "batch" && !estimate.batch_supported)} onClick={() => void actionsRef.current.startExecution()} /></span>
          <Button label="취소/중단" variant="secondary" isDisabled={!execBusy || !runId} onClick={() => void actionsRef.current.cancelExecution()} /></span>
        </div>
        {estimate && (
          <div className="exec-estimate">
            <dl className="estimate-grid">
              <div>
                <dt>모델</dt>
                <dd>{estimate.model}</dd>
              </div>
              <div>
                <dt>방식</dt>
                <dd>{modeLabel(estimate.mode)}</dd>
              </div>
              <div>
                <dt>대상</dt>
                <dd>
                  {estimate.runnable_count}장 <span className="estimate-sub">(완료로 건너뜀 {estimate.skipped_count}장)</span>
                </dd>
              </div>
              <div>
                <dt>예상 금액</dt>
                <dd className="estimate-cost">
                  {estimate.total_usd === null
                    ? "가격 미검증 모델·방식이라 금액 대신 장수와 상한으로 확인함"
                    : "$" + estimate.total_usd.toFixed(4) + (estimate.per_job_usd === null ? "" : " (장당 $" + estimate.per_job_usd.toFixed(4) + ")")}
                </dd>
              </div>
              <div>
                <dt>누적 사용량</dt>
                <dd>${estimate.used_usd.toFixed(4)}</dd>
              </div>
              <div>
                <dt>상한</dt>
                <dd>{estimate.cap_usd === null ? "없음" : "$" + estimate.cap_usd.toFixed(4)}</dd>
              </div>
              <div>
                <dt>가격 기준일</dt>
                <dd>{estimate.price_basis} (USD)</dd>
              </div>
              {estimateTimeText(estimate, execConcurrency) && (
                <div>
                  <dt>예상 소요시간</dt>
                  <dd>{estimateTimeText(estimate, execConcurrency)}</dd>
                </div>
              )}
            </dl>
            {execMode === "batch" && !estimate.batch_supported && (
              <p className="error">Batch 모드를 지원하지 않는 모델입니다.</p>
            )}
            {estimate.unknown_price && (
              <p className="error">일부 가격을 확인하지 못했습니다. 미검증 항목은 금액 상한 검사가 제한됩니다.</p>
            )}
            {estimate.over_cap && (
              <p className="error">예상 금액이 비용 상한을 초과합니다. 장수를 줄이거나 실행바의 비용 상한 금액을 올리세요.</p>
            )}
          </div>
        )}
        {finishSummary && (
          <div className="finish-summary" role="status">
            <dl className="estimate-grid">
              <div><dt>상태</dt><dd>{finishSummary.status}</dd></div>
              <div><dt>성공</dt><dd>{finishSummary.succeeded}</dd></div>
              <div><dt>실패</dt><dd>{finishSummary.failed}</dd></div>
              <div><dt>취소</dt><dd>{finishSummary.cancelled}</dd></div>
              <div><dt>차단</dt><dd>{finishSummary.blocked}</dd></div>
              <div><dt>건너뜀</dt><dd>{finishSummary.skipped}</dd></div>
              <div><dt>사용 금액</dt><dd>${finishSummary.used_usd.toFixed(4)}</dd></div>
              <div><dt>최대 동시수</dt><dd>{finishSummary.max_concurrent}</dd></div>
            </dl>
            {finishSummary.message && <p className="finish-message">{finishSummary.message}</p>}
          </div>
        )}
        <p className="status-line" role="status">{execLogLast}</p>
      </div>
    </section>
  );
});

interface SettingsSectionActions {
  startOnboarding: () => Promise<void>;
  skipOnboarding: () => void;
  setKeyInput: (value: string) => void;
  saveKey: () => Promise<void>;
  testKey: () => Promise<void>;
  deleteKey: () => Promise<void>;
  updateDefaults: (patch: Partial<AppDefaults>) => void;
  setThemeSetting: (value: ThemeSetting) => void;
  setFontPt: (value: number) => void;
  setFontPtText: (value: string) => void;
  startTutorial: () => void;
  startTutorialAt: (chapterId: string) => void;
}

interface SettingsSectionProps {
  visible: boolean;
  showOnboarding: boolean;
  keyStatus: string;
  keyInput: string;
  keyMessage: string;
  defaults: AppDefaults;
  themeSetting: ThemeSetting;
  fontPt: number;
  fontPtText: string;
  keyInputRef: RefObject<HTMLInputElement | null>;
  actionsRef: RefObject<SettingsSectionActions>;
}

const SettingsSection = memo(function SettingsSection({
  visible,
  showOnboarding,
  keyStatus,
  keyInput,
  keyMessage,
  defaults,
  themeSetting,
  fontPt,
  fontPtText,
  keyInputRef,
  actionsRef,
}: SettingsSectionProps) {
  return (
    <section className={"category-page" + (visible ? "" : " hidden")} aria-label="설정">
      <div className="settings-scroll">
        <h2>설정</h2>
        {showOnboarding && (
          <div className="onboarding-card">
            <h3>API 키 등록 안내</h3>
            <p>프롬프트와 이미지가 Google로 전송됩니다. 아래에서 키를 등록한 뒤 시작할 수 있습니다.</p>
            <div className="row">
              <Button label="시작" variant="secondary" onClick={() => void actionsRef.current.startOnboarding()} />
              <Button label="건너뛰기" variant="ghost" onClick={() => actionsRef.current.skipOnboarding()} />
            </div>
          </div>
        )}
        <section className="settings-section" data-tutorial="api-key">
          <h3>API 키</h3>
          <p className="inspector-info">API 키 상태: {keyStatus}</p>
          <label className="exec-field">
            <span>API 키</span>
            <input ref={keyInputRef} type="password" aria-label="API 키" value={keyInput} autoComplete="off" onChange={(event) => actionsRef.current.setKeyInput(event.target.value)} placeholder="입력한 키는 표시되지 않습니다" />
          </label>
          <p className="description">키는 Windows 자격증명 저장소에 보관됩니다</p>
          <div className="row">
            <Button label="저장" variant="primary" onClick={() => void actionsRef.current.saveKey()} />
            <Button label="연결 테스트" variant="secondary" onClick={() => void actionsRef.current.testKey()} />
            <Button label="삭제" variant="ghost" onClick={() => void actionsRef.current.deleteKey()} />
          </div>
          {keyMessage && <p className="result" role="status">{keyMessage}</p>}
        </section>
        <section className="settings-section" data-tutorial="settings-defaults">
          <h3>기본값</h3>
          <label className="exec-field">
            <span>기본 채팅 모델</span>
            <select aria-label="기본 채팅 모델" value={defaults.chatModel} onChange={(event) => actionsRef.current.updateDefaults({ chatModel: event.target.value })}>
              {CHAT_CANDIDATES.map((model) => (
                <option key={model} value={model}>{model}</option>
              ))}
            </select>
          </label>
          <label className="exec-field">
            <span>기본 이미지 모델</span>
            <select aria-label="기본 이미지 모델" value={defaults.imageModel} onChange={(event) => actionsRef.current.updateDefaults({ imageModel: event.target.value })}>
              {IMAGE_CANDIDATES.map((model) => (
                <option key={model} value={model}>{model} ({IMAGE_PRICE_HINT[model] ?? "가격 미검증"})</option>
              ))}
            </select>
          </label>
          <p className="inspector-info">기본 규격</p>
          <PresetPicker value={defaults.preset} onChange={(value) => actionsRef.current.updateDefaults({ preset: value })} />
          <label className="exec-field">
            <span>기본 실행 방식</span>
            <select aria-label="기본 실행 방식" value={defaults.mode} onChange={(event) => actionsRef.current.updateDefaults({ mode: event.target.value })}>
              <option value="parallel">바로 생성</option>
              <option value="batch">Batch 모드</option>
            </select>
            {defaults.mode === "batch" && <p className="field-help">Batch 모드: 한 번에 맡기고 완료되면 받아옵니다. 시간이 더 걸릴 수 있습니다.</p>}
          </label>
        </section>
        <section className="settings-section" data-tutorial="settings-display">
          <h3>화면</h3>
          <label className="exec-field">
            <span>테마</span>
            <select aria-label="테마" value={themeSetting} onChange={(event) => actionsRef.current.setThemeSetting(event.target.value as ThemeSetting)}>
              <option value="system">시스템 설정</option>
              <option value="light">라이트</option>
              <option value="dark">다크</option>
            </select>
          </label>
          <p className="inspector-info">글자 크기</p>
          <div className="row font-pt-row" role="group" aria-label="글자 크기">
            <button type="button" className="chip" aria-label="글자 크기 줄이기" onClick={() => actionsRef.current.setFontPt(clampFontPt(fontPt - 1))}>−</button>
            <label className="exec-field font-pt-field">
              <span>글자 크기(pt)</span>
              <input
                aria-label="글자 크기(pt)"
                inputMode="numeric"
                value={fontPtText}
                onChange={(event) => actionsRef.current.setFontPtText(event.target.value)}
                onBlur={() => actionsRef.current.setFontPt(clampFontPt(Number(fontPtText)))}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    (event.target as HTMLInputElement).blur();
                  }
                }}
              />
            </label>
            <span className="font-pt-value">{fontPt}pt</span>
            <button type="button" className="chip" aria-label="글자 크기 키우기" onClick={() => actionsRef.current.setFontPt(clampFontPt(fontPt + 1))}>+</button>
          </div>
        </section>
        <section className="settings-section" data-tutorial="settings-reference">
          <h3>채팅 모델 참고 정보</h3>
          <p className="description">표의 응답시간은 평균값이고 금액은 USD/백만 토큰입니다</p>
          <table className="ref-table">
            <thead>
              <tr>
                <th>모델</th>
                <th>평균 응답시간</th>
                <th>Standard 입력/출력 (USD/백만 토큰)</th>
                <th>Batch 출력</th>
              </tr>
            </thead>
            <tbody>
              {CHAT_REFERENCE.map((row) => (
                <tr key={row.model}>
                  <td>{row.model}</td>
                  <td>{row.avg}</td>
                  <td>{row.standard}</td>
                  <td>{row.batch}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
        <section className="settings-section">
          <h3>이미지 모델 참고 정보</h3>
          <p className="description">표의 금액은 USD/장입니다</p>
          <table className="ref-table">
            <thead>
              <tr>
                <th>모델</th>
                <th>1K</th>
                <th>2K</th>
                <th>4K</th>
                <th>Batch</th>
                <th>평균 시간</th>
                <th>Batch 가능</th>
              </tr>
            </thead>
            <tbody>
              {IMAGE_REFERENCE.map((row) => (
                <tr key={row.name}>
                  <td>{row.name}</td>
                  <td>{row.p1k}</td>
                  <td>{row.p2k}</td>
                  <td>{row.p4k}</td>
                  <td>{row.batch}</td>
                  <td>{row.avg}</td>
                  <td>{row.batchOk}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
        <section className="settings-section" data-tutorial="settings-about">
          <h3>앱 정보</h3>
          <div className="about-brand">
            <img className="about-logo" src="/app-logo.png" alt="Img Gen Studio 로고" width={48} height={48} />
            <div className="about-meta">
              <p className="inspector-info">Img Gen Studio 버전 1.0.0 · MIT 라이선스</p>
              <p className="description">코드 서명이 없어 설치 시 Windows 경고가 뜰 수 있습니다</p>
            </div>
          </div>
          <h4 className="tutorial-setting-title">튜토리얼</h4>
          <p className="description">처음 쓰는 분을 위한 안내입니다. 전체를 다시 보거나 원하는 부분만 골라 볼 수 있습니다.</p>
          <div className="row">
            <div className="tutorial-chapters">
              <Button label="전체 다시 보기" variant="primary" onClick={() => actionsRef.current.startTutorial()} />
              {TUTORIAL_CHAPTERS.map((ch) => (
                <Button key={ch.id} label={ch.label} variant="secondary" onClick={() => actionsRef.current.startTutorialAt(ch.id)} />
              ))}
            </div>
          </div>
        </section>
      </div>
    </section>
  );
});

function App() {
  // TASK-DEV-003 세션 상태
  const [parentDir, setParentDir] = useState("");
  const [sessionTitle, setSessionTitle] = useState("");
  const [capEnabled, setCapEnabled] = useState(false);
  const [capInput, setCapInput] = useState("");
  const [sessionPath, setSessionPath] = useState(
    () => localStorage.getItem("dev003-session-path") ?? "",
  );
  const [jobs, setJobs] = useState<JobView[]>([]);
  const [sessionErrors, setSessionErrors] = useState<string[]>([]);
  const [missingFiles, setMissingFiles] = useState<string[]>([]);
  const [editId, setEditId] = useState("");
  const [editPromptKo, setEditPromptKo] = useState("");
  const [editPreset, setEditPreset] = useState("1:1/1K");
  const [dev003Log, setDev003Log] = useState<string[]>([]);
  const [dev003Busy, setDev003Busy] = useState(false);

  // TASK-DEV-004 실행 엔진 상태
  const [execModel, setExecModel] = useState("gemini-3.1-flash-image");
  const [execMode, setExecMode] = useState("parallel");
  const [execConcurrency, setExecConcurrency] = useState("3");
  const [selectedJobs, setSelectedJobs] = useState<string[]>([]);
  const [estimate, setEstimate] = useState<EstimateView | null>(null);
  const [execBusy, setExecBusy] = useState(false);
  const [runId, setRunId] = useState<string | null>(null);
  const [jobStatus, setJobStatus] = useState<Record<string, string>>({});
  const [execLog, setExecLog] = useState<string[]>([]);
  const [finishSummary, setFinishSummary] = useState<FinishedPayload | null>(null);
  const [galleryFilter, setGalleryFilter] = useState("전체");
  const [galleryQuery, setGalleryQuery] = useState("");
  const [thumbs, setThumbs] = useState<Record<string, string>>({});
  const [inspectJobId, setInspectJobId] = useState("");
  const [inspectAttemptN, setInspectAttemptN] = useState<number | null>(null);
  const [previewUrl, setPreviewUrl] = useState("");
  const [exportDir, setExportDir] = useState("");
  const [galleryLog, setGalleryLog] = useState<string[]>([]);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [category, setCategory] = useState("채팅");
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [tutorialIntro, setTutorialIntro] = useState(false);
  const [tutorialStep, setTutorialStep] = useState<number | null>(null);
  const [tutorialRect, setTutorialRect] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  const [tutorialIndexOpen, setTutorialIndexOpen] = useState(false);
  const tutorialCardRef = useRef<HTMLDivElement | null>(null);
  const [tutorialCardH, setTutorialCardH] = useState(260);
  const [inspectorTouched, setInspectorTouched] = useState(false);
  const [defaults, setDefaults] = useState<AppDefaults>(() => {
    try {
      const raw = localStorage.getItem("app-defaults-v1");
      if (raw) {
        return { chatModel: "gemini-3.5-flash-lite", imageModel: "gemini-3.1-flash-image", preset: "1:1/1K", mode: "parallel", ...(JSON.parse(raw) as Partial<AppDefaults>) };
      }
    } catch {
      // 파싱 오류는 기본값으로 대체함
    }
    return { chatModel: "gemini-3.5-flash-lite", imageModel: "gemini-3.1-flash-image", preset: "1:1/1K", mode: "parallel" };
  });
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [summaries, setSummaries] = useState<SessionSummary[]>([]);
  const [chatMessages, setChatMessages] = useState<ChatMessage[]>([]);
  const [chatReadyFor, setChatReadyFor] = useState("");
  const [draftResetSeq, setDraftResetSeq] = useState(0);
  const [chatModel, setChatModel] = useState("gemini-3.5-flash-lite");
  const [chatBusy, setChatBusy] = useState(false);
  const [expandedJob, setExpandedJob] = useState("");
  const [promptEditing, setPromptEditing] = useState(false);
  const [lightbox, setLightbox] = useState<{ title: string; caption: string; url: string } | null>(null);
  const [sidebarRail, setSidebarRail] = useState<"auto" | "rail" | "wide">(() => {
    const saved = localStorage.getItem("app-sidebar-v1");
    return saved === "rail" || saved === "wide" ? saved : "auto";
  });
  const [gallerySize, setGallerySize] = useState<"small" | "normal" | "large">(() => {
    const saved = localStorage.getItem("app-gallery-size");
    return saved === "small" || saved === "large" ? saved : "normal";
  });
  const [gallerySort, setGallerySort] = useState<"item" | "recent">(() =>
    localStorage.getItem("app-gallery-sort") === "recent" ? "recent" : "item",
  );
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number; jobId: string; attemptN: number; rel: string } | null>(null);
  const [showDeleteProject, setShowDeleteProject] = useState(false);
  const [gallerySelectMode, setGallerySelectMode] = useState(false);
  const [unseenItemPaths, setUnseenItemPaths] = useState<string[]>(() => {
    try {
      const parsed = JSON.parse(localStorage.getItem("items-unseen-v1") ?? "[]") as unknown;
      return Array.isArray(parsed) ? parsed.filter((entry): entry is string => typeof entry === "string") : [];
    } catch {
      return [];
    }
  });
  const [nearBottom, setNearBottom] = useState(true);
  const [showOnboarding, setShowOnboarding] = useState(false);
  const [keyStatus, setKeyStatus] = useState("확인 중");
  const [keyInput, setKeyInput] = useState("");
  const [keyMessage, setKeyMessage] = useState("");
  const [themeSetting, setThemeSetting] = useState<ThemeSetting>(() => {
    const saved = localStorage.getItem("app-theme-v1");
    return saved === "light" || saved === "dark" ? saved : "system";
  });
  const [fontPt, setFontPt] = useState<number>(() => {
    const saved = Number(localStorage.getItem("app-font-pt-v1"));
    if (Number.isFinite(saved) && saved >= 10 && saved <= 18) {
      return saved;
    }
    const legacy = localStorage.getItem("app-font-scale");
    if (legacy === "small") {
      return 11;
    }
    if (legacy === "large") {
      return 14;
    }
    return 12;
  });
  const [fontPtText, setFontPtText] = useState("12");
  const chatScrollRef = useRef<HTMLDivElement | null>(null);
  const keyInputRef = useRef<HTMLInputElement | null>(null);
  const chatSeqRef = useRef(0);
  const inspectorOpenerRef = useRef<HTMLElement | null>(null);
  const lightboxOpenerRef = useRef<HTMLElement | null>(null);
  const appliedPathRef = useRef("");
  const sessionPathRef = useRef<string>(localStorage.getItem("dev003-session-path") ?? "");
  const sessionRefreshSeqRef = useRef(0);
  // 삭제한 프로젝트 경로를 기록해 진행 중이던 채팅 응답이 삭제된 세션을 되살리지 않게 함
  const closedSessionPathsRef = useRef<Set<string>>(new Set());
  const summariesSeqRef = useRef(0);
  const translatedRefs = useRef<Set<string>>(new Set());
  const frameRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const thumbLoadedSigRef = useRef("");
  const thumbInFlightSigRef = useRef("");
  const thumbSeqRef = useRef(0);
  const previewSeqRef = useRef(0);
  // 렌더마다 반복되는 필터·정렬·선택 계산을 입력 상태가 바뀔 때만 다시 수행함
  const galleryJobs = useMemo(
    () => filteredGalleryJobs(),
    [jobs, galleryFilter, galleryQuery, gallerySort],
  );
  const selectableJobIds = useMemo(
    () =>
      jobs
        .filter((job) => !!job.id && job.errors.length === 0 && !isCompletedJob(job))
        .map((job) => job.id as string),
    [jobs],
  );
  const selectedJobSet = useMemo(() => new Set(selectedJobs), [selectedJobs]);
  const selectedAttemptCount = useMemo(
    () =>
      jobs.reduce(
        (count, job) =>
          count +
          job.attempts.filter((attempt) => attempt.selected && attempt.status === "succeeded" && !attempt.in_trash)
            .length,
        0,
      ),
    [jobs],
  );
  const interruptedJobs = useMemo(() => getInterruptedJobs(), [jobs]);

  function log003(line: string) {
    setDev003Log((prev) => [...prev, line]);
  }
  function logGallery(line: string) {
    setGalleryLog((prev) => [...prev.slice(-119), line]);
  }

  function triggerMissingTranslation(path: string, jobsList: JobView[]) {
    if (translatedRefs.current.has(path)) {
      return;
    }
    const missing = jobsList.some((job) => !job.prompt_ko?.trim() && job.prompt.trim());
    if (!missing) {
      return;
    }
    translatedRefs.current.add(path);
    void invoke<number>("translate_missing_prompts", { path })
      .then((count) => {
        if (count > 0) {
          log003("[결과] 한글 설명 번역 " + count + "건 완료");
          if (sessionPathRef.current === path) {
            void refreshSession(path).catch(() => undefined);
          }
        }
      })
      .catch((error) => {
        translatedRefs.current.delete(path);
        log003("[오류] 한글 설명 번역 실패: " + String(error));
      });
  }

  function thumbSignature(path: string, keys: string[]): string {
    return JSON.stringify([path, Array.from(new Set(keys)).sort()]);
  }

  async function loadThumbsForSession(view: SessionView, force = false) {
    if (!view.path) {
      return;
    }
    const expectedKeys: string[] = [];
    for (const job of view.jobs) {
      if (!job.id) {
        continue;
      }
      for (const attempt of job.attempts) {
        if (attempt.status === "succeeded" && attempt.artifact_exists) {
          expectedKeys.push(JSON.stringify([job.id, attempt.n]));
        }
      }
    }
    const expectedSig = thumbSignature(view.path, expectedKeys);
    if (
      !force &&
      (thumbLoadedSigRef.current === expectedSig || thumbInFlightSigRef.current === expectedSig)
    ) {
      return;
    }
    const seq = thumbSeqRef.current + 1;
    thumbSeqRef.current = seq;
    thumbInFlightSigRef.current = expectedSig;
    try {
      const list = await invoke<ThumbView[]>("list_thumbnails", { path: view.path });
      if (seq !== thumbSeqRef.current || sessionPathRef.current !== view.path) {
        return;
      }
      const map: Record<string, string> = {};
      for (const entry of list) {
        map[thumbKeyOf(entry.job_id, entry.attempt_n)] = entry.data_url;
      }
      const responseKeys = list.flatMap((entry) =>
        entry.job_id ? [JSON.stringify([entry.job_id, entry.attempt_n])] : [],
      );
      setThumbs(map);
      thumbLoadedSigRef.current =
        thumbSignature(view.path, responseKeys) === expectedSig ? expectedSig : "";
      logGallery("썸네일 " + list.length + "장 준비");
    } catch (error) {
      if (seq === thumbSeqRef.current && sessionPathRef.current === view.path) {
        thumbLoadedSigRef.current = "";
        logGallery("[오류] 썸네일 준비 실패: " + String(error));
      }
    } finally {
      if (seq === thumbSeqRef.current && thumbInFlightSigRef.current === expectedSig) {
        thumbInFlightSigRef.current = "";
      }
    }
  }

  function readRecentPaths(): string[] {
    try {
      const parsed = JSON.parse(localStorage.getItem("recent-sessions-v1") ?? "[]") as Array<{ path: string }>;
      return parsed.map((entry) => entry.path).filter(Boolean);
    } catch {
      return [];
    }
  }

  function upsertRecent(path: string) {
    try {
      const prev = JSON.parse(localStorage.getItem("recent-sessions-v1") ?? "[]") as Array<{ path: string; openedAt: number }>;
      const next = [{ path, openedAt: Date.now() }, ...prev.filter((entry) => entry.path !== path)].slice(0, 20);
      localStorage.setItem("recent-sessions-v1", JSON.stringify(next));
    } catch {
      // 저장소 오류는 무시함
    }
  }

  async function loadSummaries() {
    const seq = summariesSeqRef.current + 1;
    summariesSeqRef.current = seq;
    const paths = readRecentPaths();
    if (paths.length === 0) {
      setSummaries([]);
      return;
    }
    try {
      const list = await invoke<SessionSummary[]>("list_session_summaries", { paths });
      if (seq === summariesSeqRef.current) {
        setSummaries(list);
      }
    } catch {
      if (seq === summariesSeqRef.current) {
        setSummaries([]);
      }
    }
  }

  function readStoredChat(path: string): ChatMessage[] | null {
    try {
      const raw = localStorage.getItem("chat-v1:" + path);
      if (raw) {
        const parsed = JSON.parse(raw) as ChatMessage[];
        if (Array.isArray(parsed)) {
          return parsed;
        }
      }
    } catch {
      // 파싱 오류는 무시함
    }
    return null;
  }

  function writeStoredChat(path: string, messages: ChatMessage[]) {
    try {
      localStorage.setItem("chat-v1:" + path, JSON.stringify(messages));
    } catch {
      // 저장소 오류는 무시함
    }
  }

  function routeChatMessage(originPath: string, updater: (messages: ChatMessage[]) => ChatMessage[]) {
    if (originPath === sessionPathRef.current) {
      setChatMessages((prev) => updater(prev));
    } else if (!closedSessionPathsRef.current.has(originPath) && readRecentPaths().includes(originPath)) {
      const stored = readStoredChat(originPath) ?? [];
      writeStoredChat(originPath, updater(stored));
    }
  }

  function loadChatMessages(path: string, jobCount: number): ChatMessage[] {
    const stored = readStoredChat(path);
    if (stored) {
      return stored;
    }
    if (jobCount > 0) {
      return [{ id: 0, role: "system", text: "기존 프로젝트입니다. 생성 항목 " + jobCount + "개가 있습니다." }];
    }
    return [];
  }

  function nextChatId(): number {
    chatSeqRef.current += 1;
    return chatSeqRef.current;
  }

  async function checkKeyStatus(): Promise<boolean> {
    try {
      const found = await invoke<boolean>("has_api_key");
      setKeyStatus(found ? "등록됨" : "없음");
      return found;
    } catch {
      setKeyStatus("없음");
      return false;
    }
  }

  async function requireApiKey(): Promise<boolean> {
    const found = await checkKeyStatus();
    if (!found) {
      setCategory("설정");
      logExec("[오류] API 키가 등록되지 않았습니다. 설정에서 키를 등록하세요.");
    }
    return found;
  }
  function resetActiveSession(closedPath?: string) {
    if (closedPath) {
      closedSessionPathsRef.current.add(closedPath);
    }
    sessionRefreshSeqRef.current += 1;
    thumbSeqRef.current += 1;
    thumbLoadedSigRef.current = "";
    thumbInFlightSigRef.current = "";
    previewSeqRef.current += 1;
    appliedPathRef.current = "";
    sessionPathRef.current = "";
    localStorage.removeItem("dev003-session-path");
    setSessionPath("");
    setJobs([]);
    setSessionErrors([]);
    setMissingFiles([]);
    setSelectedJobs([]);
    setEstimate(null);
    setJobStatus({});
    setExpandedJob("");
    setThumbs({});
    setPreviewUrl("");
    setInspectorOpen(false);
    setInspectorTouched(false);
    setLightbox(null);
    setContextMenu(null);
    setChatMessages([]);
    setChatReadyFor("");
    setDraftResetSeq((seq) => seq + 1);
    setChatBusy(false);
    setNearBottom(true);
  }

  function applySession(view: SessionView, forceThumbReload = false) {
    setSessionPath(view.path);
    sessionPathRef.current = view.path;
    closedSessionPathsRef.current.delete(view.path);
    localStorage.setItem("dev003-session-path", view.path);
    setJobs((prev) => mergeUnchangedJobs(prev, view.jobs));
    setSessionErrors((prev) => (sameStringArray(prev, view.errors) ? prev : view.errors));
    setMissingFiles((prev) => (sameStringArray(prev, view.missing) ? prev : view.missing));
    const validIds = view.jobs
      .filter((job) => job.errors.length === 0 && job.id && !isCompletedJob(job))
      .map((job) => job.id as string);
    setSelectedJobs((prev) => (sameStringArray(prev, validIds) ? prev : validIds));
    setEstimate(null);
    setJobStatus((prev) => (Object.keys(prev).length === 0 ? prev : {}));
    const manifest = view.manifest as { session?: { concurrency?: number; image_model?: string; mode?: string; chat_model?: string; cost_cap_usd?: number | null } } | null;
    if (manifest?.session?.image_model) {
      setExecModel(manifest.session.image_model);
    }
    if (manifest?.session?.mode === "parallel" || manifest?.session?.mode === "batch") {
      setExecMode(manifest.session.mode);
    }
    const isNewSession = appliedPathRef.current !== view.path;
    appliedPathRef.current = view.path;
    if (isNewSession) {
      if (manifest?.session?.chat_model) {
        setChatModel(manifest.session.chat_model);
      }
      if (manifest?.session?.cost_cap_usd) {
        setCapEnabled(true);
        setCapInput(String(manifest.session.cost_cap_usd));
      } else {
        setCapEnabled(false);
        setCapInput("");
      }
      setExpandedJob("");
    }
    upsertRecent(view.path);
    setChatMessages(loadChatMessages(view.path, view.jobs.length));
    setChatReadyFor(view.path);
    void loadSummaries();
    void loadThumbsForSession(view, forceThumbReload);
    void triggerMissingTranslation(view.path, view.jobs);
  }

  async function refreshSession(path: string, forceThumbReload = false) {
    const seq = sessionRefreshSeqRef.current + 1;
    sessionRefreshSeqRef.current = seq;
    const view = await invoke<SessionView>("load_session", { path });
    if (seq === sessionRefreshSeqRef.current) {
      applySession(view, forceThumbReload);
    }
    return view;
  }

  async function openExplorer(rel: string | null) {
    if (!sessionPath) {
      return;
    }
    try {
      await invoke("open_in_explorer", { path: sessionPath, rel });
      log003("[결과] 탐색기 열기: " + (rel ? sessionPath + "\\" + rel : sessionPath));
    } catch (error) {
      log003("[오류] 탐색기 열기 실패: " + String(error));
    }
  }

  async function deleteCurrentProject() {
    if (!sessionPath || dev003Busy) {
      return;
    }
    const targetPath = sessionPath;
    const targetTitle = summaries.find((entry) => entry.path === targetPath)?.title ?? targetPath;
    setDev003Busy(true);
    try {
      await invoke("delete_project", { path: targetPath });
      setShowDeleteProject(false);
      localStorage.removeItem("chat-v1:" + targetPath);
      localStorage.removeItem("chat-input:" + targetPath);
      try {
        const prev = JSON.parse(localStorage.getItem("recent-sessions-v1") ?? "[]") as Array<{ path: string }>;
        localStorage.setItem("recent-sessions-v1", JSON.stringify(prev.filter((entry) => entry.path !== targetPath)));
      } catch {
        // 저장소 오류는 무시함
      }
      closedSessionPathsRef.current.add(targetPath);
      translatedRefs.current.delete(targetPath);
      thumbSeqRef.current += 1;
      thumbLoadedSigRef.current = "";
      thumbInFlightSigRef.current = "";
      previewSeqRef.current += 1;
      setThumbs({});
      setPreviewUrl("");
      setInspectorOpen(false);
      setInspectorTouched(false);
      setLightbox(null);
      setContextMenu(null);
      setExpandedJob("");
      const nextPath = readRecentPaths().find((path) => path !== targetPath) ?? "";
      appliedPathRef.current = "";
      sessionPathRef.current = nextPath;
      log003("[결과] 프로젝트 삭제 완료: " + targetTitle);
      if (nextPath) {
        setChatMessages([]);
        setChatReadyFor("");
        setChatBusy(false);
        setSessionPath(nextPath);
        setDraftResetSeq((seq) => seq + 1);
        try {
          await refreshSession(nextPath);
        } catch (error) {
          log003("[오류] 다음 프로젝트 열기 실패: " + String(error));
          resetActiveSession(nextPath);
        }
      } else {
        resetActiveSession();
      }
      await loadSummaries();
    } catch (error) {
      log003("[오류] 프로젝트 삭제 실패: " + String(error));
    } finally {
      setDev003Busy(false);
    }
  }

  async function pickFolder() {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "폴더 선택",
    });
    if (typeof selected === "string") {
      setParentDir(selected);
      log003("선택한 폴더: " + selected);
    }
  }

  async function createNewSession() {
    setDev003Busy(true);
    try {
      const view = await invoke<SessionView>("create_session", {
        parent: parentDir,
        title: sessionTitle,
        costCapUsd: null,
        chatModel: defaults.chatModel,
        imageModel: defaults.imageModel,
        preset: defaults.preset,
        mode: defaults.mode,
      });
      applySession(view);
      log003("[결과] 새 프로젝트 생성: " + view.path);
    } catch (error) {
      log003("[오류] 프로젝트 생성 실패: " + String(error));
    } finally {
      setDev003Busy(false);
    }
  }

  async function generateBundle(request: string, commonStyle: string, count: number, preset: string): Promise<string[]> {
    const created = await invoke<string[]>("generate_bundle", {
      path: sessionPath,
      request,
      commonStyle,
      count,
      preset,
      chatModel: chatModel,
    });
    return created.map((line) => line.split(":")[0].trim());
  }


  async function reloadSession() {
    setDev003Busy(true);
    try {
      const view = await refreshSession(sessionPath, true);
      log003(
        "[결과] 새로고침: 생성 항목 " +
          view.jobs.length +
          "건, 오류 " +
          view.errors.length +
          "건, 없음 " +
          view.missing.length +
          "건",
      );
    } catch (error) {
      log003("[오류] 새로고침 실패: " + String(error));
    } finally {
      setDev003Busy(false);
    }
  }

  async function saveCurrentEdit(): Promise<SaveEditResult | null> {
    if (!editId) {
      return null;
    }
    return invoke<SaveEditResult>("save_job_edit", {
      path: sessionPath,
      id: editId,
      promptKo: editPromptKo,
      preset: editPreset,
      chatModel: chatModel,
    });
  }

  async function saveEdit() {
    setDev003Busy(true);
    try {
      const result = await saveCurrentEdit();
      if (result) {
        if (result.warning) {
          log003("[오류] " + result.warning);
        } else {
          log003("[결과] 편집 저장 완료: " + editId);
        }
        setPromptEditing(false);
        await refreshSession(sessionPath);
      }
    } catch (error) {
      log003("[오류] 편집 저장 실패: " + String(error));
    } finally {
      setDev003Busy(false);
    }
  }

  useEffect(() => {
    const pt = clampFontPt(fontPt);
    document.documentElement.style.fontSize = (pt * 96) / 72 + "px";
    localStorage.setItem("app-font-pt-v1", String(pt));
    setFontPtText(String(pt));
  }, [fontPt]);

  useEffect(() => {
    localStorage.setItem("app-theme-v1", themeSetting);
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const applyTheme = () => {
      const dark = themeSetting === "dark" || (themeSetting === "system" && media.matches);
      document.documentElement.classList.toggle("app-dark", dark);
    };
    applyTheme();
    media.addEventListener("change", applyTheme);
    return () => media.removeEventListener("change", applyTheme);
  }, [themeSetting]);

  useEffect(() => {
    void checkKeyStatus().then((found) => {
      if (!found && localStorage.getItem("onboarding-skip") !== "1") {
        setShowOnboarding(true);
        setCategory("설정");
      }
    });
    const initialPath = sessionPathRef.current;
    if (initialPath) {
      void refreshSession(initialPath).catch((error) => {
        log003("[오류] 프로젝트 불러오기 실패: " + String(error));
        void loadSummaries();
      });
    } else {
      void loadSummaries();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!localStorage.getItem("app-tutorial-v1")) {
      setTutorialIntro(true);
    }
  }, []);

  useEffect(() => {
    if (tutorialStep === null) return;
    const onResize = () => measureTutorialTarget(tutorialStep, false);
    window.addEventListener("resize", onResize);
    window.addEventListener("scroll", onResize, true);
    return () => {
      window.removeEventListener("resize", onResize);
      window.removeEventListener("scroll", onResize, true);
    };
  }, [tutorialStep]);

  useLayoutEffect(() => {
    if (tutorialStep !== null && tutorialCardRef.current) {
      setTutorialCardH(tutorialCardRef.current.offsetHeight);
    }
  }, [tutorialStep, tutorialIndexOpen]);

  useEffect(() => {
    setExecConcurrency(String(Math.max(1, selectedJobs.length)));
  }, [selectedJobs.length]);

  useEffect(() => {
    if (chatReadyFor && chatReadyFor === sessionPath) {
      localStorage.setItem("chat-v1:" + sessionPath, JSON.stringify(chatMessages));
    }
  }, [chatMessages, sessionPath, chatReadyFor]);

  useEffect(() => {
    localStorage.setItem("items-unseen-v1", JSON.stringify(unseenItemPaths));
  }, [unseenItemPaths]);

  useEffect(() => {
    if (category === "생성 항목" && sessionPath && unseenItemPaths.includes(sessionPath)) {
      setUnseenItemPaths((prev) => prev.filter((path) => path !== sessionPath));
    }
  }, [category, sessionPath, unseenItemPaths]);

  useEffect(() => {
    if (!inspectorOpen && !lightbox && !contextMenu && !showDeleteProject) {
      return;
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        if (lightbox) {
          closeLightbox();
        } else if (contextMenu) {
          setContextMenu(null);
        } else if (showDeleteProject) {
          setShowDeleteProject(false);
        } else {
          closeInspector();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectorOpen, lightbox, contextMenu, showDeleteProject]);

  useEffect(() => {
    const el = chatScrollRef.current;
    if (el && nearBottom) {
      el.scrollTop = el.scrollHeight;
    }
  }, [chatMessages, nearBottom]);

  function buildAdviceHistory(messages: ChatMessage[]): AdviceTurnView[] {
    const turns: AdviceTurnView[] = [];
    for (const message of messages) {
      if (message.role === "user") {
        turns.push({ role: "user", text: message.text });
      } else if (message.role === "assistant") {
        if (message.card) {
          const draft =
            "[초안] 공통 스타일: " + message.card.style + " / 개수: " + message.card.count + " / 규격: " + message.card.preset +
            (message.card.confirmed ? " / 확정: 생성 항목 " + message.card.confirmed.join(", ") : " / 미확정");
          turns.push({ role: "assistant", text: (message.text ? message.text + "\n" : "") + draft });
        } else if (message.text) {
          turns.push({ role: "assistant", text: message.text });
        }
      }
    }
    return turns;
  }

  async function sendChatRequest(rawText: string, onAccepted: () => void) {
    const text = rawText.trim();
    if (!text || !sessionPath || chatBusy) {
      return;
    }
    const originPath = sessionPath;
    if (!(await requireApiKey())) {
      return;
    }
    if (sessionPathRef.current !== originPath || closedSessionPathsRef.current.has(originPath)) {
      return;
    }
    const userId = nextChatId();
    const pendingId = nextChatId();
    const requestContext = [...chatMessages.filter((entry) => entry.role === "user").map((entry) => entry.text), text]
      .join(" / ")
      .slice(-2000);
    const history = buildAdviceHistory([...chatMessages, { id: userId, role: "user", text }]);
    const latestCard = [...chatMessages].reverse().find((entry) => entry.card && !entry.card.confirmed)?.card;
    const draft = latestCard
      ? JSON.stringify({ style: latestCard.style, count: latestCard.count, preset: latestCard.preset })
      : null;
    setChatMessages((prev) => [
      ...prev,
      { id: userId, role: "user", text },
      { id: pendingId, role: "assistant", text: "" },
    ]);
    onAccepted();
    setNearBottom(true);
    setChatBusy(true);
    try {
      const advice = await invoke<AdviceView>("chat_advise", { model: chatModel, history, draft });
      if (closedSessionPathsRef.current.has(originPath)) {
        return;
      }
      const card: ChatCard = {
        request: requestContext,
        style: advice.style,
        count: String(advice.count),
        preset: advice.preset,
        confirmed: null,
      };
      routeChatMessage(originPath, (prev) =>
        prev.map((entry) => (entry.id === pendingId ? { id: pendingId, role: "assistant", text: advice.reply, card } : entry)),
      );
      if (!advice.ready) {
        log003("AI가 추가 정보를 질문합니다. 답변을 입력하거나 초안을 직접 수정하세요");
      }
    } catch (error) {
      if (!closedSessionPathsRef.current.has(originPath)) {
        routeChatMessage(originPath, (prev) =>
          prev.map((entry) =>
            entry.id === pendingId ? { id: pendingId, role: "assistant", text: "AI 응답을 받지 못했습니다: " + String(error) } : entry,
          ),
        );
        log003("[오류] AI 조언 실패: " + String(error));
      }
    } finally {
      setChatBusy(false);
    }
  }
  function updateCard(messageId: number, patch: Partial<ChatCard>) {
    setChatMessages((prev) =>
      prev.map((message) =>
        message.id === messageId && message.card ? { ...message, card: { ...message.card, ...patch } } : message,
      ),
    );
  }

  async function confirmCard(messageId: number) {
    const message = chatMessages.find((entry) => entry.id === messageId);
    if (!message?.card || message.card.confirmed) {
      return;
    }
    const originPath = sessionPath;
    setDev003Busy(true);
    try {
      const ids = await generateBundle(message.card.request, message.card.style, Number(message.card.count) || 1, message.card.preset);
      if (closedSessionPathsRef.current.has(originPath)) {
        return;
      }
      routeChatMessage(originPath, (prev) =>
        prev.map((entry) =>
          entry.id === messageId && entry.card ? { ...entry, card: { ...entry.card, confirmed: ids } } : entry,
        ),
      );
      localStorage.setItem("chat-last-style", message.card.style);
      localStorage.setItem("chat-last-preset", message.card.preset);
      setUnseenItemPaths((prev) => (prev.includes(originPath) ? prev : [...prev, originPath]));
      log003("[결과] 프롬프트 생성: 생성 항목 " + ids.join(", "));
      if (sessionPathRef.current === originPath) {
        await refreshSession(originPath);
      }
    } catch (error) {
      log003("[오류] 프롬프트 생성 실패: " + String(error));
    } finally {
      setDev003Busy(false);
    }
  }

  function onChatScroll() {
    const el = chatScrollRef.current;
    if (!el) {
      return;
    }
    setNearBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 64);
  }

  function scrollChatBottom() {
    const el = chatScrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
    setNearBottom(true);
  }

  function measureTutorialTarget(stepIdx: number, scroll = true) {
    const step = TUTORIAL_STEPS[stepIdx];
    if (!step?.target) {
      setTutorialRect(null);
      return;
    }
    const el = document.querySelector('[data-tutorial="' + step.target + '"]');
    if (!el) {
      setTutorialRect(null);
      return;
    }
    if (scroll) el.scrollIntoView({ block: "center", inline: "nearest" });
    window.setTimeout(() => {
      const r = el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        setTutorialRect({ x: r.x, y: r.y, w: r.width, h: r.height });
      } else {
        setTutorialRect(null);
      }
    }, 60);
  }

  function finishTutorial() {
    setTutorialIntro(false);
    setTutorialStep(null);
    setTutorialRect(null);
    try {
      localStorage.setItem("app-tutorial-v1", "done");
    } catch {
      // 저장소 오류는 무시함
    }
  }

  function goTutorialStep(idx: number) {
    const step = TUTORIAL_STEPS[idx];
    if (!step) {
      finishTutorial();
      return;
    }
    if (step.category) setCategory(step.category);
    if (step.setup === "createForm") setShowCreateForm(true);
    if (step.setup === "panel") {
      const first = jobs.find((entry) => entry.id);
      if (first) inspectJob(first);
    }
    setTutorialIndexOpen(false);
    setTutorialStep(idx);
    window.setTimeout(() => measureTutorialTarget(idx), 80);
  }

  function startTutorial() {
    setTutorialIntro(false);
    goTutorialStep(0);
  }

  function startTutorialAt(chapterId: string) {
    const idx = TUTORIAL_STEPS.findIndex((entry) => entry.chapter === chapterId);
    setTutorialIntro(false);
    goTutorialStep(idx >= 0 ? idx : 0);
  }

  function closeInspector() {
    setInspectorOpen(false);
    inspectorOpenerRef.current?.focus();
  }

  function closeLightbox() {
    setLightbox(null);
    lightboxOpenerRef.current?.focus();
  }

  function toggleSidebarRail() {
    setSidebarRail((prev) => {
      const next = prev === "rail" ? "wide" : "rail";
      localStorage.setItem("app-sidebar-v1", next);
      return next;
    });
  }

  function updateDefaults(patch: Partial<AppDefaults>) {
    setDefaults((prev) => {
      const next = { ...prev, ...patch };
      localStorage.setItem("app-defaults-v1", JSON.stringify(next));
      return next;
    });
  }

  async function saveKey() {
    if (!keyInput.trim()) {
      setKeyMessage("API 키를 입력하세요");
      return;
    }
    try {
      await invoke("set_api_key", { key: keyInput });
      setKeyInput("");
      setKeyStatus("등록됨");
      setKeyMessage("저장되었습니다");
      setShowOnboarding(false);
    } catch (error) {
      setKeyMessage("저장 실패: " + String(error));
    }
  }

  async function testKey() {
    try {
      await invoke("test_api_key");
      setKeyMessage("연결 테스트 성공");
      void checkKeyStatus();
    } catch (error) {
      setKeyMessage("연결 테스트 실패: " + String(error));
    }
  }

  async function deleteKey() {
    try {
      await invoke("delete_api_key");
      setKeyStatus("없음");
      setKeyMessage("삭제되었습니다");
    } catch (error) {
      setKeyMessage("삭제 실패: " + String(error));
    }
  }

  async function startOnboarding() {
    const found = await checkKeyStatus();
    if (found) {
      setShowOnboarding(false);
    } else {
      setKeyMessage("키를 저장한 뒤 시작할 수 있습니다");
    }
  }

  function skipOnboarding() {
    localStorage.setItem("onboarding-skip", "1");
    setShowOnboarding(false);
  }

  function jobMatchesGallery(job: JobView): boolean {
    const query = galleryQuery.trim().toLowerCase();
    const haystack = ((job.id ?? "") + " " + job.prompt + " " + (job.prompt_ko ?? "")).toLowerCase();
    if (query && !haystack.includes(query)) {
      return false;
    }
    if (galleryFilter === "전체") {
      return true;
    }
    if (galleryFilter === "선택") {
      const displayed = displayAttemptFor(job, false);
      return !!displayed?.selected;
    }
    if (galleryFilter === "실패") {
      const latest = job.attempts[job.attempts.length - 1];
      return job.status === "failed" || latest?.status === "failed";
    }
    if (galleryFilter === "대기") {
      return (
        !displayAttemptFor(job, false) &&
        ["pending", "queued", "running", "retrying", "interrupted", "cancelled"].includes(job.status)
      );
    }
    if (galleryFilter === "휴지통") {
      return job.attempts.some((attempt) => attempt.in_trash);
    }
    return true;
  }

  function filteredGalleryJobs(): JobView[] {
    const list = jobs.filter(jobMatchesGallery);
    if (gallerySort !== "recent") {
      return list;
    }
    return [...list].sort((a, b) => {
      const ta = a.attempts[a.attempts.length - 1]?.finished_at ?? "";
      const tb = b.attempts[b.attempts.length - 1]?.finished_at ?? "";
      return tb.localeCompare(ta);
    });
  }

  function currentInspectJob(): JobView | null {
    return jobs.find((job) => job.id === inspectJobId) ?? null;
  }

  function currentInspectAttempt(job: JobView): AttemptView | null {
    const byNumber = job.attempts.find((attempt) => attempt.n === inspectAttemptN);
    if (byNumber) {
      return byNumber;
    }
    return displayAttemptFor(job, false) ?? job.attempts[job.attempts.length - 1] ?? null;
  }

  async function openPreview(attempt: AttemptView | null) {
    const seq = previewSeqRef.current + 1;
    previewSeqRef.current = seq;
    const originPath = sessionPathRef.current;
    if (!attempt?.artifact_path) {
      setPreviewUrl("");
      return;
    }
    try {
      const url = await invoke<string>("load_artifact", { path: originPath, rel: attempt.artifact_path });
      if (seq === previewSeqRef.current && sessionPathRef.current === originPath) {
        setPreviewUrl(url);
      }
    } catch {
      if (seq === previewSeqRef.current && sessionPathRef.current === originPath) {
        setPreviewUrl("");
      }
    }
  }

  function openContextMenu(
    event: { clientX: number; clientY: number; preventDefault: () => void },
    job: JobView,
    attempt: AttemptView | null,
  ) {
    event.preventDefault();
    if (!job.id || !attempt?.artifact_path) {
      return;
    }
    setContextMenu({ x: event.clientX, y: event.clientY, jobId: job.id, attemptN: attempt.n, rel: attempt.artifact_path });
  }

  async function copyArtifactPath(rel: string) {
    const full = sessionPath + "\\" + rel.replace(/\//g, "\\");
    try {
      await navigator.clipboard.writeText(full);
      logGallery("[결과] 경로 복사: " + full);
      return;
    } catch {
      const ta = document.createElement("textarea");
      ta.value = full;
      document.body.appendChild(ta);
      ta.select();
      try {
        document.execCommand("copy");
        logGallery("[결과] 경로 복사: " + full);
      } catch (error) {
        logGallery("[오류] 경로 복사 실패: " + String(error));
      }
      ta.remove();
    }
  }

  function handleGalleryFrameKey(
    event: { key: string; preventDefault: () => void },
    job: JobView,
    disp: AttemptView | null,
  ) {
    const list = galleryJobs;
    const idx = list.findIndex((entry) => entry.file_name === job.file_name);
    const focusAt = (i: number) => {
      const target = list[i];
      if (target) {
        frameRefs.current[target.file_name]?.focus();
      }
    };
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      event.preventDefault();
      focusAt(Math.min(idx + 1, list.length - 1));
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      event.preventDefault();
      focusAt(Math.max(idx - 1, 0));
    } else if (event.key === " ") {
      event.preventDefault();
      if (job.id && disp) {
        void toggleAttemptSelected(job.id, disp.n, !disp.selected);
      }
    } else if (event.key === "Delete") {
      if (job.id && disp) {
        void trashAttemptOf(job.id, disp.n);
      }
    }
  }

  async function openLightbox(job: JobView, attempt: AttemptView | null, opener?: HTMLElement) {
    if (!attempt?.artifact_path) {
      inspectJob(job, attempt?.n, opener);
      return;
    }
    try {
      const url = await invoke<string>("load_artifact", { path: sessionPath, rel: attempt.artifact_path });
      if (opener) {
        lightboxOpenerRef.current = opener;
      }
      setLightbox({ title: (job.id ?? job.file_name) + " 크게 보기", caption: job.prompt, url });
    } catch (error) {
      logGallery("[오류] 크게 보기 실패: " + String(error));
    }
  }

  function syncPanelTarget(job: JobView, attemptN?: number, loadPreview = false) {
    const attempt =
      attemptN !== undefined
        ? job.attempts.find((entry) => entry.n === attemptN) ?? null
        : displayAttemptFor(job, false) ?? job.attempts[job.attempts.length - 1] ?? null;
    setInspectJobId(job.id ?? "");
    setInspectAttemptN(attempt?.n ?? null);
    setEditId(job.id ?? "");
    setEditPromptKo(job.prompt_ko || job.prompt);
    setEditPreset(job.preset);
    setConfirmDelete(null);
    setPromptEditing(false);
    setInspectorTouched(true);
    if (loadPreview) {
      void openPreview(attempt);
    } else {
      previewSeqRef.current += 1;
      setPreviewUrl("");
    }
  }

  function inspectJob(job: JobView, attemptN?: number, opener?: HTMLElement) {
    if (opener) {
      inspectorOpenerRef.current = opener;
    }
    syncPanelTarget(job, attemptN, true);
    setInspectorOpen(true);
  }

  function openInspectorFromRail() {
    const job = currentInspectJob();
    if (job) {
      void openPreview(currentInspectAttempt(job));
    }
    setInspectorOpen(true);
  }

  async function toggleAttemptSelected(jobId: string, attemptN: number, selected: boolean) {
    try {
      await invoke("set_attempt_selected", { path: sessionPath, jobId, attemptN, selected });
      await refreshSession(sessionPath);
    } catch (error) {
      logGallery("[오류] 선택 저장 실패: " + String(error));
    }
  }

  async function trashAttemptOf(jobId: string, attemptN: number) {
    try {
      await invoke("trash_attempt", { path: sessionPath, jobId, attemptN });
      logGallery("[휴지통] " + jobId + " a" + attemptN + " 이동");
      await refreshSession(sessionPath);
    } catch (error) {
      logGallery("[오류] 휴지통 이동 실패: " + String(error));
    }
  }

  async function restoreAttemptOf(jobId: string, attemptN: number) {
    try {
      await invoke("restore_attempt", { path: sessionPath, jobId, attemptN });
      logGallery("[복구] " + jobId + " a" + attemptN + " 복구");
      await refreshSession(sessionPath);
    } catch (error) {
      logGallery("[오류] 복구 실패: " + String(error));
    }
  }

  async function deleteAttemptOf(jobId: string, attemptN: number) {
    try {
      await invoke("delete_attempt_permanent", { path: sessionPath, jobId, attemptN });
      logGallery("[영구 삭제] " + jobId + " a" + attemptN + " 삭제");
      setConfirmDelete(null);
      if (inspectJobId === jobId && inspectAttemptN === attemptN) {
        previewSeqRef.current += 1;
        setPreviewUrl("");
        setInspectAttemptN(null);
      }
      await refreshSession(sessionPath);
    } catch (error) {
      logGallery("[오류] 영구 삭제 실패: " + String(error));
    }
  }

  async function regenerateAndRun() {
    if (!inspectJobId) {
      return;
    }
    if (!(await requireApiKey())) {
      return;
    }
    setExecBusy(true);
    try {
      let promptEn = currentInspectJob()?.prompt ?? editPromptKo;
      const sourceJob = currentInspectJob();
      if (sourceJob && editPromptKo !== (sourceJob.prompt_ko ?? "")) {
        const saved = await saveCurrentEdit();
        if (saved) {
          promptEn = saved.job.prompt;
        }
      }
      const created = await invoke<JobView>("regenerate_job", {
        path: sessionPath,
        jobId: inspectJobId,
        prompt: promptEn,
        promptKo: editPromptKo,
        preset: editPreset,
      });
      const newId = created.id ?? "";
      logExec("[재생성] " + inspectJobId + " -> " + newId + " v" + (created.version ?? "-"));
      await refreshSession(sessionPath);
      inspectJob(created);
      if (!(await syncCostCap())) {
        setExecBusy(false);
        return;
      }
      let estimate: EstimateView;
      try {
        estimate = await invoke<EstimateView>("estimate_execution", {
          path: sessionPath,
          jobIds: [newId],
          model: execModel,
          mode: execMode,
        });
      } catch (error) {
        setExecBusy(false);
        logExec("[오류] 재생성 견적 실패: " + String(error));
        return;
      }
      if (estimate.over_cap) {
        setExecBusy(false);
        logExec("[오류] 재생성 생성 항목 " + newId + "은 만들었지만 비용 상한 초과로 실행을 중단했습니다");
        return;
      }
      if (execMode === "batch" && !estimate.batch_supported) {
        setExecBusy(false);
        logExec("[오류] Batch를 지원하지 않는 모델입니다");
        return;
      }
      const id = await invoke<string>("execute_jobs", {
        path: sessionPath,
        jobIds: [newId],
        model: execModel,
        mode: execMode,
        concurrency: Number(execConcurrency) || undefined,
        source: "real",
        mockScenario: null,
      });
      setRunId(id);
      setFinishSummary(null);
      logExec("[재생성 실행 시작] " + id + " " + newId);
    } catch (error) {
      setExecBusy(false);
      logExec("[오류] 재생성 실패: " + String(error));
    }
  }

  async function pickExportFolder() {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "저장 경로 선택",
    });
    if (typeof selected === "string") {
      setExportDir(selected);
      logGallery("저장 경로: " + selected);
    }
  }

  async function runExport() {
    try {
      const result = await invoke<ExportResult>("export_selected", {
        path: sessionPath,
        destDir: exportDir,
      });
      logGallery(
        "[내보내기] 복사 " + result.copied.length + "건 (" + result.copied.join(", ") +
          ") / 건너뜀 " + result.skipped.length + "건 (" + result.skipped.join(", ") + ")",
      );
    } catch (error) {
      logGallery("[오류] 내보내기 실패: " + String(error));
    }
  }
  function logExec(line: string) {
    setExecLog((prev) => [...prev.slice(-119), line]);
  }

  function getInterruptedJobs(): JobView[] {
    return jobs.filter((job) => {
      const latest = job.attempts[job.attempts.length - 1];
      return job.status === "interrupted" || latest?.status === "interrupted";
    });
  }

  function resumeInterrupted() {
    const ids = getInterruptedJobs()
      .map((job) => job.id)
      .filter((id): id is string => !!id);
    if (ids.length === 0) {
      return;
    }
    setSelectedJobs(ids);
    setEstimate(null);
    setCategory("생성 항목");
    logExec("[선택] 중단 항목 재개 대상 " + ids.length + "개를 골랐습니다. 견적 확인 후 실행하세요");
  }

  function retryFailedItems() {
    const ids = jobs
      .filter((job) => {
        const latest = job.attempts[job.attempts.length - 1];
        return !!job.id && job.errors.length === 0 && (job.status === "failed" || latest?.status === "failed");
      })
      .map((job) => job.id as string);
    if (ids.length === 0) {
      logExec("[안내] 재시도할 실패 항목이 없습니다");
      return;
    }
    setSelectedJobs(ids);
    setEstimate(null);
    logExec("[선택] 실패 항목 " + ids.length + "개를 골랐습니다. 견적 확인 후 실행하세요");
  }

  function toggleJob(id: string, checked: boolean) {
    setSelectedJobs((prev) => {
      if (checked) {
        return prev.includes(id) ? prev : [...prev, id];
      }
      return prev.filter((entry) => entry !== id);
    });
    setEstimate(null);
  }

  async function syncCostCap(): Promise<boolean> {
    if (!sessionPath) {
      return false;
    }
    if (!capEnabled) {
      try {
        await invoke("set_cost_cap", { path: sessionPath, capUsd: null });
      } catch (error) {
        logExec("[오류] 비용 상한 해제 실패: " + String(error));
        return false;
      }
      return true;
    }
    const value = Number(capInput.trim());
    if (!capInput.trim() || Number.isNaN(value) || value <= 0) {
      logExec("[오류] 비용 상한을 켰으면 금액(USD)을 입력하세요");
      return false;
    }
    try {
      await invoke("set_cost_cap", { path: sessionPath, capUsd: value });
    } catch (error) {
      logExec("[오류] 비용 상한 저장 실패: " + String(error));
      return false;
    }
    return true;
  }

  async function requestEstimate() {
    setExecBusy(true);
    if (!(await syncCostCap())) {
      setExecBusy(false);
      return;
    }
    try {
      const view = await invoke<EstimateView>("estimate_execution", {
        path: sessionPath,
        jobIds: selectedJobs,
        model: execModel,
        mode: execMode,
      });
      setEstimate(view);
      logExec(
        "[견적] 대상 " + view.runnable_count + "장, 건너뜀 " + view.skipped_count +
          "장, 예상 " + (view.total_usd === null ? "가격 미검증" : "$" + view.total_usd.toFixed(4)) +
          ", 누적 $" + view.used_usd.toFixed(4) +
          ", 상한 " + (view.cap_usd === null ? "없음" : "$" + view.cap_usd.toFixed(4)),
      );
    } catch (error) {
      logExec("[오류] 견적 확인 실패: " + String(error));
    } finally {
      setExecBusy(false);
    }
  }

  async function startExecution() {
    if (!(await requireApiKey())) {
      return;
    }
    setJobStatus({});
    setExecBusy(true);
    if (!(await syncCostCap())) {
      setExecBusy(false);
      return;
    }
    try {
      const id = await invoke<string>("execute_jobs", {
        path: sessionPath,
        jobIds: selectedJobs,
        model: execModel,
        mode: execMode,
        concurrency: Number(execConcurrency) || undefined,
        source: "real",
        mockScenario: null,
      });
      setRunId(id);
      setFinishSummary(null);
      setEstimate(null);
      logExec("[실행 시작] " + id + " " + execModel + " " + execMode + " 동시성 " + execConcurrency);
    } catch (error) {
      setExecBusy(false);
      logExec("[오류] 실행 시작 실패: " + String(error));
    }
  }

  async function cancelExecution() {
    if (!runId) {
      return;
    }
    try {
      await invoke("cancel_execution", { runId });
      logExec("[취소 요청] " + runId);
    } catch (error) {
      logExec("[오류] 취소 실패: " + String(error));
    }
  }

  useEffect(() => {
    let disposed = false;
    let cleanups: Array<() => void> = [];
    // execution-progress 이벤트를 requestAnimationFrame(16ms) 단위로 병합해 대량 실행 시 재렌더 폭주를 막음
    let pendingStatus: Record<string, string> = {};
    let hasPendingStatus = false;
    let pendingLogs: string[] = [];
    let rafId: number | null = null;

    const flushProgress = () => {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      if (hasPendingStatus) {
        const statusPatch = pendingStatus;
        pendingStatus = {};
        hasPendingStatus = false;
        setJobStatus((prev) => ({ ...prev, ...statusPatch }));
      }
      if (pendingLogs.length > 0) {
        const logsBatch = pendingLogs;
        pendingLogs = [];
        setExecLog((prev) => [...prev, ...logsBatch].slice(-120));
      }
    };

    const scheduleFlush = () => {
      if (rafId === null) {
        rafId = window.requestAnimationFrame(() => {
          rafId = null;
          flushProgress();
        });
      }
    };

    async function setup() {
      try {
        const unlistenProgress = await listen<ProgressPayload>("execution-progress", (event) => {
          const payload = event.payload;
          if (payload.job_id) {
            pendingStatus[payload.job_id] = payload.status;
            hasPendingStatus = true;
          }
          pendingLogs.push(
            "[" + (payload.job_id ?? "run") + "] " + payload.status +
              " attempt=" + (payload.attempt_n ?? "-") + " retry=" + payload.retry_count +
              (payload.message ? " " + payload.message : ""),
          );
          scheduleFlush();
        });
        const unlistenFinished = await listen<FinishedPayload>("execution-finished", (event) => {
          const payload = event.payload;
          const finishLine =
            "[종료] " + payload.status + " 성공 " + payload.succeeded + " 실패 " + payload.failed +
              " 취소 " + payload.cancelled + " 차단 " + payload.blocked + " 건너뜀 " + payload.skipped +
              " 사용 $" + payload.used_usd.toFixed(4) + " max_concurrent=" + payload.max_concurrent;
          // 예약된 rAF를 취소하고 대기 중이던 진행 로그 뒤에 종료 로그를 순서대로 즉시 flush함
          if (rafId !== null) {
            window.cancelAnimationFrame(rafId);
            rafId = null;
          }
          pendingStatus = {};
          hasPendingStatus = false;
          const logsBatch = pendingLogs;
          pendingLogs = [];
          setFinishSummary(payload);
          setExecLog((prev) => [...prev, ...logsBatch, finishLine].slice(-120));
          setExecBusy(false);
          setRunId(null);
          setJobStatus({});
          const path = localStorage.getItem("dev003-session-path");
          if (path) {
            void refreshSession(path).catch((error) => logExec("[오류] 프로젝트 갱신 실패: " + String(error)));
          }
        });
        if (disposed) {
          unlistenProgress();
          unlistenFinished();
        } else {
          cleanups = [unlistenProgress, unlistenFinished];
        }
      } catch (error) {
        logExec("[오류] 진행 이벤트 구독 실패: " + String(error));
      }
    }
    void setup();
    return () => {
      disposed = true;
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      cleanups.forEach((cleanup) => cleanup());
    };
    // refreshSession은 경로를 인자로 받으므로 최초 마운트 클로저로 충분함
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const allSelectableSelected =
    selectableJobIds.length > 0 && selectableJobIds.every((id) => selectedJobSet.has(id));
  // 활성 프로젝트가 없으면 이전 메시지 상태가 남아 있어도 채팅에 표시하지 않음
  const visibleChatMessages = sessionPath ? chatMessages : [];
  // 카드마다 전체 메시지를 복사·탐색하지 않고 최신 미확정 초안을 한 번만 찾음
  let latestDraftId: number | undefined;
  for (let index = visibleChatMessages.length - 1; index >= 0; index -= 1) {
    const entry = visibleChatMessages[index];
    if (entry.card && !entry.card.confirmed) {
      latestDraftId = entry.id;
      break;
    }
  }

  function toggleSelectAllJobs() {
    if (allSelectableSelected) {
      setSelectedJobs([]);
    } else {
      setSelectedJobs(selectableJobIds);
    }
    setEstimate(null);
  }

  const chatComposerActionsRef = useRef<ChatComposerActions>({
    setChatModel,
    sendChatRequest,
  });
  const galleryActionsRef = useRef<GallerySectionActions>({
    setGalleryFilter,
    setGalleryQuery,
    setGallerySize,
    setGallerySort,
    toggleGallerySelectMode: () => setGallerySelectMode((value) => !value),
    pickExportFolder,
    runExport,
    toggleAttemptSelected,
    openLightbox,
    handleGalleryFrameKey,
    openContextMenu,
    inspectJob,
  });
  const itemsActionsRef = useRef<ItemsSectionActions>({
    syncPanelTarget,
    setExpandedJob,
    toggleJob,
    inspectJob,
    toggleSelectAllJobs,
    setExecModeAndResetEstimate: (mode) => {
      setExecMode(mode);
      setEstimate(null);
    },
    setExecModelAndResetEstimate: (model) => {
      setExecModel(model);
      setEstimate(null);
    },
    setExecConcurrency,
    setCapEnabledAndResetEstimate: (enabled) => {
      setCapEnabled(enabled);
      setEstimate(null);
    },
    setCapInputAndResetEstimate: (value) => {
      setCapInput(value);
      setEstimate(null);
    },
    retryFailedItems,
    requestEstimate,
    startExecution,
    cancelExecution,
  });
  const settingsActionsRef = useRef<SettingsSectionActions>({
    startOnboarding,
    skipOnboarding,
    setKeyInput,
    saveKey,
    testKey,
    deleteKey,
    updateDefaults,
    setThemeSetting,
    setFontPt,
    setFontPtText,
    startTutorial,
    startTutorialAt,
  });

  useLayoutEffect(() => {
    chatComposerActionsRef.current = {
      setChatModel,
      sendChatRequest,
    };
    galleryActionsRef.current = {
      setGalleryFilter,
      setGalleryQuery,
      setGallerySize,
      setGallerySort,
      toggleGallerySelectMode: () => setGallerySelectMode((value) => !value),
      pickExportFolder,
      runExport,
      toggleAttemptSelected,
      openLightbox,
      handleGalleryFrameKey,
      openContextMenu,
      inspectJob,
    };
    itemsActionsRef.current = {
      syncPanelTarget,
      setExpandedJob,
      toggleJob,
      inspectJob,
      toggleSelectAllJobs,
      setExecModeAndResetEstimate: (mode) => {
        setExecMode(mode);
        setEstimate(null);
      },
      setExecModelAndResetEstimate: (model) => {
        setExecModel(model);
        setEstimate(null);
      },
      setExecConcurrency,
      setCapEnabledAndResetEstimate: (enabled) => {
        setCapEnabled(enabled);
        setEstimate(null);
      },
      setCapInputAndResetEstimate: (value) => {
        setCapInput(value);
        setEstimate(null);
      },
      retryFailedItems,
      requestEstimate,
      startExecution,
      cancelExecution,
    };
    settingsActionsRef.current = {
      startOnboarding,
      skipOnboarding,
      setKeyInput,
      saveKey,
      testKey,
      deleteKey,
      updateDefaults,
      setThemeSetting,
      setFontPt,
      setFontPtText,
      startTutorial,
      startTutorialAt,
    };
  });

  return (
    <Theme theme={neutralTheme} mode={themeSetting}>
      <main className={"workspace" + (sidebarRail !== "auto" ? " sidebar-" + sidebarRail : "")}>
        <nav className="category-menu" aria-label="카테고리">
          <div className="sidebar-brand" title="Img Gen Studio">
            <img className="sidebar-logo" src="/app-logo.png" alt="" width={24} height={24} aria-hidden="true" />
            <p className="eyebrow">Img Gen Studio</p>
          </div>
          {["채팅", "생성 항목", "갤러리"].map((name) => (
            <button type="button" key={name} data-tutorial={name === "채팅" ? "cat-chat" : name === "생성 항목" ? "cat-items" : "cat-gallery"} className={"cat-btn" + (category === name ? " cat-on" : "")} aria-current={category === name ? "page" : undefined} aria-label={name} title={name} onClick={() => setCategory(name)}>
              <span className="cat-icon" aria-hidden="true">{CATEGORY_ICONS[name]}</span>
              <span className="cat-label">{name}</span>
              {name === "생성 항목" && sessionPath && unseenItemPaths.includes(sessionPath) && (
                <span className="item-dot" aria-hidden="true" />
              )}
            </button>
          ))}
          <button type="button" className="side-settings-btn sidebar-toggle-btn" aria-label={sidebarRail === "rail" ? "사이드바 펼치기" : "사이드바 접기"} aria-pressed={sidebarRail === "rail"} title={sidebarRail === "rail" ? "사이드바 펼치기" : "사이드바 접기"} onClick={toggleSidebarRail}>
            <span className="cat-icon" aria-hidden="true">
              {sidebarRail === "rail" ? (
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m6 17 5-5-5-5M13 17l5-5-5-5" /></svg>
              ) : (
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m11 17-5-5 5-5M18 17l-5-5 5-5" /></svg>
              )}
            </span>
            <span className="cat-label">{sidebarRail === "rail" ? "펼치기" : "접기"}</span>
          </button>
          <button type="button" className={"cat-btn" + (category === "설정" ? " cat-on" : "") + " cat-bottom"} data-tutorial="cat-settings" aria-current={category === "설정" ? "page" : undefined} aria-label="설정" title="설정" onClick={() => setCategory("설정")}>
            <span className="cat-icon" aria-hidden="true">{CATEGORY_ICONS["설정"]}</span>
            <span className="cat-label">설정</span>
          </button>
          <p className="key-status menu-foot"><span className={"status-dot " + (keyStatus === "등록됨" ? "ok" : "none")} />API 키 {keyStatus}</p>
        </nav>
        <div className="content-column">
          <header className="topbar">
            <label className="exec-field topbar-select" data-tutorial="project-select">
              <span>프로젝트</span>
              <select aria-label="프로젝트 선택" value={sessionPath} onChange={(event) => { const path = event.target.value; if (path) { setSessionPath(path); sessionPathRef.current = path; void refreshSession(path).catch((error) => log003("[오류] 프로젝트 전환 실패: " + String(error))); } }}>
                <option value="">프로젝트 선택</option>
                {summaries.map((summary) => (
                  <option key={summary.path} value={summary.path}>{summary.title}</option>
                ))}
              </select>
            </label>
            <div className="topbar-field">
              <span className="field-label">현재 프로젝트 폴더</span>
              <span className="path-readonly" title={sessionPath || undefined}>{sessionPath || "선택되지 않음"}</span>
            </div>
            <button type="button" className="folder-icon-btn" data-tutorial="folder-open" aria-label="프로젝트 폴더 탐색기에서 열기" disabled={!sessionPath} onClick={() => void openExplorer(null)}>
              <svg width="20" height="20" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill="currentColor" /></svg>
            </button>
            <span data-tutorial="project-delete"><Button label="프로젝트 삭제" variant="destructive" isDisabled={!sessionPath || execBusy || dev003Busy} onClick={() => setShowDeleteProject(true)} /></span>
            <Button label="새로고침" variant="secondary" isDisabled={dev003Busy || !sessionPath} onClick={() => void reloadSession()} />
            <span data-tutorial="new-project" className={"new-project-toggle" + (showCreateForm ? " toggle-on" : "")}><Button label="새 프로젝트" variant="primary" aria-expanded={showCreateForm} onClick={() => setShowCreateForm((value) => !value)} /></span>
          </header>
          {interruptedJobs.length > 0 && (
            <div className="resume-banner" role="status">
              <p>중단된 항목이 있습니다: {interruptedJobs.map((job) => job.id ?? job.file_name).join(", ")}</p>
              <Button label="재개하기" variant="primary" onClick={resumeInterrupted} />
            </div>
          )}
          {showCreateForm && (
                        <div className="create-form top-form" data-tutorial="create-form">
              <TextInput label="프로젝트 이름" value={sessionTitle} onChange={(value) => setSessionTitle(value)} placeholder="예: 테스트 프로젝트" />
              <div className="create-field">
                <TextInput label="폴더" value={parentDir} onChange={(value) => setParentDir(value)} placeholder="프로젝트를 만들 폴더 경로" />
              </div>
              <Button label="폴더 선택" variant="secondary" isDisabled={dev003Busy} onClick={() => void pickFolder()} />
              <Button label="새 프로젝트 만들기" variant="primary" isDisabled={dev003Busy} onClick={() => void createNewSession()} />
            </div>
          )}
          <section className={"category-page" + (category === "채팅" ? "" : " hidden")} aria-label="채팅">
            <section className="chat-panel" aria-label="대화">
              <div className="chat-scroll" ref={chatScrollRef} onScroll={onChatScroll}>
                <div className="chat-thread-inner" key={sessionPath || "no-project"}>
                  {visibleChatMessages.map((message) => {
                    if (message.role === "user") {
                      return <div className="chat-user" key={message.id}>{message.text}</div>;
                    }
                    if (message.role === "system") {
                      return <div className="chat-system" key={message.id}>{message.text}</div>;
                    }
                    const card = message.card;
                    if (!card) {
                      return (
                        <div className="chat-assistant" key={message.id}>
                          <p className="chat-reply">{message.text || "AI가 응답을 준비하고 있습니다…"}</p>
                        </div>
                      );
                    }
                    return (
                      <div className="chat-assistant" key={message.id}>
                        {message.text && <p className="chat-reply">{message.text}</p>}
                        {card.confirmed ? (
                          <p className="inspector-info">생성됨 · 생성 항목 {card.confirmed.join(", ")}</p>
                        ) : message.id === latestDraftId ? (
                          <div data-tutorial="advice-card">
                            <TextInput label="공통 스타일" value={card.style} onChange={(value) => updateCard(message.id, { style: value })} placeholder="예: cinematic light, photorealistic" />
                            <TextInput label="개수" value={card.count} onChange={(value) => updateCard(message.id, { count: value })} placeholder="3" />
                            <p className="inspector-info">규격</p>
                            <PresetPicker value={card.preset} onChange={(value) => updateCard(message.id, { preset: value })} />
                            <span data-tutorial="prompt-gen-btn"><Button label="프롬프트 생성" variant="primary" isDisabled={dev003Busy || chatBusy || !sessionPath} onClick={() => void confirmCard(message.id)} /></span>
                          </div>
                        ) : (
                          <p className="inspector-info">
                            이전 초안 · 공통 스타일: {card.style || "-"} · 개수: {card.count} · 규격: {card.preset}
                          </p>
                        )}
                      </div>
                    );
                  })}
                  
{visibleChatMessages.length === 0 && <p className="description">요청을 입력하면 대화가 시작됩니다</p>}
                </div>
              </div>
              {!nearBottom && visibleChatMessages.length > 0 && (
                <button type="button" className="jump-bottom" onClick={scrollChatBottom}>맨 아래로 이동</button>
              )}
              <ChatComposer
                sessionPath={sessionPath}
                draftResetSeq={draftResetSeq}
                isChatActive={category === "채팅"}
                chatModel={chatModel}
                chatBusy={chatBusy}
                actionsRef={chatComposerActionsRef}
              />
              
{!sessionPath && <p className="description">먼저 프로젝트를 만들거나 목록에서 선택하세요</p>}
            <p className="status-line" role="status">{dev003Log[dev003Log.length - 1] ?? ""}</p>
            </section>
          </section>
          <GallerySection
            visible={category === "갤러리"}
            sessionPath={sessionPath}
            galleryFilter={galleryFilter}
            galleryQuery={galleryQuery}
            gallerySize={gallerySize}
            gallerySort={gallerySort}
            gallerySelectMode={gallerySelectMode}
            exportDir={exportDir}
            selectedAttemptCount={selectedAttemptCount}
            galleryJobs={galleryJobs}
            thumbs={thumbs}
            jobStatus={jobStatus}
            inspectorOpen={inspectorOpen}
            galleryLogLast={galleryLog[galleryLog.length - 1] ?? ""}
            frameRefs={frameRefs}
            actionsRef={galleryActionsRef}
          />
          <ItemsSection
            visible={category === "생성 항목"}
            sessionPath={sessionPath}
            jobs={jobs}
            missingFiles={missingFiles}
            sessionErrors={sessionErrors}
            jobStatus={jobStatus}
            thumbs={thumbs}
            expandedJob={expandedJob}
            inspectJobId={inspectJobId}
            selectedJobsCount={selectedJobs.length}
            selectedJobSet={selectedJobSet}
            allSelectableSelected={allSelectableSelected}
            selectableJobCount={selectableJobIds.length}
            inspectorOpen={inspectorOpen}
            execBusy={execBusy}
            execMode={execMode}
            execModel={execModel}
            execConcurrency={execConcurrency}
            capEnabled={capEnabled}
            capInput={capInput}
            estimate={estimate}
            runId={runId}
            finishSummary={finishSummary}
            execLogLast={execLog[execLog.length - 1] ?? ""}
            actionsRef={itemsActionsRef}
          />
          <SettingsSection
            visible={category === "설정"}
            showOnboarding={showOnboarding}
            keyStatus={keyStatus}
            keyInput={keyInput}
            keyMessage={keyMessage}
            defaults={defaults}
            themeSetting={themeSetting}
            fontPt={fontPt}
            fontPtText={fontPtText}
            keyInputRef={keyInputRef}
            actionsRef={settingsActionsRef}
          />
        </div>
        {!inspectorOpen && inspectorTouched ? (
          <aside className="inspector-rail" aria-label="상세 패널">
            <button type="button" className="side-settings-btn inspector-toggle-btn" aria-label="상세 패널 열기" title="상세 패널 열기" onClick={openInspectorFromRail}>{INSPECTOR_OPEN_ICON}</button>
          </aside>
        ) : inspectorOpen && (
          <aside className="inspector-slide" aria-label="상세 패널">
            <div className="inspector-head">
              <h2>상세 패널</h2>
              <button type="button" className="side-settings-btn inspector-toggle-btn" aria-label="상세 패널 접기" title="상세 패널 접기" onClick={closeInspector}>{INSPECTOR_CLOSE_ICON}</button>
            </div>
            {(() => {
              const job = currentInspectJob();
              if (!job) {
                return <p className="description">프레임을 선택하면 상세 패널이 표시됩니다.</p>;
              }
              const att = currentInspectAttempt(job);
              const ckey = att ? (job.id ?? "") + ":" + att.n : "";
              return (
                <>
                  {previewUrl ? (
                    <button type="button" className="preview-open-btn" aria-label="크게 보기" onClick={(event) => void openLightbox(job, att, event.currentTarget)} onContextMenu={(event) => openContextMenu(event, job, att)}>
                      <img className="inspector-preview" src={previewUrl} alt="미리보기" />
                    </button>
                  ) : (
                    <div className="frame-placeholder">미리보기 없음</div>
                  )}
                  <p className="inspector-info">{job.id ?? job.file_name}{att ? " · 생성 시도 " + att.n + " " + statusText(att.status) : ""}</p>
                  <p className="inspector-info">모델: {att?.model ?? "-"} / 규격: {job.preset}{job.parent_job ? " / 상위: " + job.parent_job + " v" + (job.version ?? "-") : ""}</p>
                  {promptEditing ? (
                    <>
                      <label className="exec-field">
                        <span>이미지 설명 편집</span>
                        <textarea
                          aria-label="이미지 설명 편집"
                          rows={5}
                          value={editPromptKo}
                          onChange={(event) => setEditPromptKo(event.target.value)}
                        />
                      </label>
                      <div className="row">
                        <Button label="편집 저장" variant="secondary" isDisabled={dev003Busy || !editId} onClick={() => void saveEdit()} />
                        <Button label="편집 취소" variant="ghost" onClick={() => { setPromptEditing(false); setEditPromptKo(job.prompt_ko || job.prompt); }} />
                      </div>
                    </>
                  ) : (
                    <button type="button" className="prompt-read" data-tutorial="panel-edit" aria-label="이미지 설명 편집" onClick={() => setPromptEditing(true)}>
                      이미지 설명: {job.prompt_ko || job.prompt}
                    </button>
                  )}
                  <p className="inspector-info">영문 프롬프트: {job.prompt}</p>
                  {att && att.artifact_path && !att.artifact_exists && <p className="error">파일 없음: {att.artifact_path}</p>}
                  {att?.error_message && <p className="error">{errorKindLabel(att.error_kind)}: {att.error_message}</p>}
                  <p className="inspector-info">규격</p>
                  <PresetPicker value={editPreset} onChange={setEditPreset} />
                  <div className="row">
                    <Button label="편집 저장" variant="secondary" isDisabled={dev003Busy || !editId} onClick={() => void saveEdit()} />
                    <Button label="재생성" variant="primary" isDisabled={execBusy || !editId} onClick={() => void regenerateAndRun()} />
                  </div>
                  <div className="row">
                    {att?.in_trash ? (
                      <Button label="복구" variant="secondary" isDisabled={!att} onClick={() => { if (job.id && att) { void restoreAttemptOf(job.id, att.n); } }} />
                    ) : (
                      <Button label="휴지통으로 이동" variant="secondary" isDisabled={!att?.artifact_path} onClick={() => { if (job.id && att) { void trashAttemptOf(job.id, att.n); } }} />
                    )}
                    {confirmDelete === ckey ? (
                      <>
                        <Button label="영구 삭제 확인" variant="primary" onClick={() => { if (job.id && att) { void deleteAttemptOf(job.id, att.n); } }} />
                        <Button label="삭제 취소" variant="ghost" onClick={() => setConfirmDelete(null)} />
                      </>
                    ) : (
                      <Button label="영구 삭제" variant="ghost" isDisabled={!att} onClick={() => setConfirmDelete(ckey)} />
                    )}
                  </div>
                  <h3>생성 시도 이력</h3>
                  <div className="history-list" data-tutorial="panel-history">
                    {job.attempts.map((hist) => {
                      const thumb = job.id ? thumbs[thumbKeyOf(job.id, hist.n)] : undefined;
                      return (
                        <div className="history-row" key={hist.n}>
                          {thumb && <img src={thumb} alt={""} />}
                          <p>
                            생성 시도 {hist.n} {statusText(hist.status)}
                            {hist.model ? " · " + hist.model : ""}
                            {hist.in_trash ? " · 휴지통" : ""}
                            {hist.selected ? " · 선택됨" : ""}
                            {hist.artifact_path && !hist.artifact_exists ? " · 파일 없음" : ""}
                            {hist.retry_count > 0 ? " · 재시도 " + hist.retry_count : ""}
                          </p>
                          <div className="history-actions">
                            <Button label="크게 보기" variant="secondary" onClick={() => inspectJob(job, hist.n)} />
                            <Button label={hist.selected ? "대표 선택 해제" : "대표로 선택"} variant="secondary" onClick={() => { if (job.id) { void toggleAttemptSelected(job.id, hist.n, !hist.selected); } }} />
                            {hist.in_trash ? (
                              <Button label="복구" variant="secondary" onClick={() => { if (job.id) { void restoreAttemptOf(job.id, hist.n); } }} />
                            ) : (
                              <Button label="휴지통으로 이동" variant="secondary" isDisabled={!hist.artifact_path} onClick={() => { if (job.id) { void trashAttemptOf(job.id, hist.n); } }} />
                            )}
                            <Button label="영구 삭제" variant="destructive" onClick={() => { if (job.id) { void deleteAttemptOf(job.id, hist.n); } }} />
                          </div>
                        </div>
                      );
                    })}
                    {job.attempts.length === 0 && <p className="description">생성 시도가 없습니다</p>}
                  </div>
                </>
              );
            })()}
          </aside>
        )}
      {tutorialIntro && (
        <div className="tutorial-intro-backdrop">
          <div className="tutorial-card tutorial-intro" role="dialog" aria-modal="true" aria-label="튜토리얼 안내">
            <h3>Img Gen Studio 사용법 안내</h3>
            <p>API 키 등록부터 채팅, 생성 항목, 갤러리까지 주요 기능을 짧게 안내합니다. 언제든 건너뛸 수 있고, 설정에서 다시 볼 수 있습니다.</p>
            <div className="tutorial-actions">
              <button type="button" className="tutorial-btn" onClick={finishTutorial}>건너뛰기</button>
              <button type="button" className="tutorial-btn tutorial-btn-primary" onClick={startTutorial}>시작하기</button>
            </div>
          </div>
        </div>
      )}
      {tutorialStep !== null && (() => {
        const step = TUTORIAL_STEPS[tutorialStep];
        if (!step) return null;
        let cardStyle: { left: number; top: number; transform?: string };
        if (tutorialRect) {
          const belowPos = tutorialRect.y + tutorialRect.h + 14;
          const spaceBelow = window.innerHeight - belowPos;
          const spaceAbove = tutorialRect.y - 14;
          const topRaw = spaceBelow >= tutorialCardH + 12 || spaceBelow >= spaceAbove ? belowPos : Math.max(12, tutorialRect.y - tutorialCardH - 14);
          cardStyle = {
            left: Math.min(Math.max(12, tutorialRect.x), Math.max(12, window.innerWidth - 332)),
            top: Math.min(Math.max(12, topRaw), Math.max(12, window.innerHeight - tutorialCardH - 12)),
          };
        } else {
          cardStyle = { left: window.innerWidth / 2, top: window.innerHeight / 2, transform: "translate(-50%, -50%)" };
        }
        return (
          <>
            {tutorialRect && (
              <div className="tutorial-ring" style={{ left: tutorialRect.x - 6, top: tutorialRect.y - 6, width: tutorialRect.w + 12, height: tutorialRect.h + 12 }} />
            )}
            <div className="tutorial-card" ref={tutorialCardRef} style={cardStyle} role="dialog" aria-label={"튜토리얼: " + step.title}>
              <h3>{step.title}</h3>
              <p>{step.body}</p>
              {step.example === "adviceCard" && !tutorialRect && (
                <div className="tutorial-mock" aria-hidden="true">
                  <p className="tutorial-mock-text">상품 사진을 어둡고 고급스러운 분위기로 만들어주세요.</p>
                  <div className="tutorial-mock-row"><span>공통 스타일</span><span className="tutorial-mock-box">cinematic light, photorealistic</span></div>
                  <div className="tutorial-mock-row"><span>개수</span><span className="tutorial-mock-box tutorial-mock-count">3</span></div>
                  <div className="tutorial-mock-row"><span>규격</span><span className="tutorial-mock-chip tutorial-mock-on">1:1 · 1K</span><span className="tutorial-mock-chip">16:9 · 2K</span></div>
                  <div className="tutorial-mock-btn">프롬프트 생성</div>
                </div>
              )}
              <p className="tutorial-count">{(TUTORIAL_CHAPTERS.find((ch) => ch.id === step.chapter)?.label ?? "") + " · " + (tutorialStep + 1) + " / " + TUTORIAL_STEPS.length}</p>
              {tutorialIndexOpen && (
                <div className="tutorial-index">
                  {TUTORIAL_CHAPTERS.map((ch) => (
                    <button key={ch.id} type="button" className={"tutorial-index-btn" + (ch.id === step.chapter ? " tutorial-index-on" : "")} onClick={() => startTutorialAt(ch.id)}>{ch.label}</button>
                  ))}
                </div>
              )}
              <div className="tutorial-actions">
                <button type="button" className="tutorial-btn" onClick={() => setTutorialIndexOpen((value) => !value)}>목차</button>
                <button type="button" className="tutorial-btn" onClick={finishTutorial}>건너뛰기</button>
                <button type="button" className="tutorial-btn" disabled={tutorialStep === 0} onClick={() => goTutorialStep(tutorialStep - 1)}>이전</button>
                <button type="button" className="tutorial-btn tutorial-btn-primary" onClick={() => goTutorialStep(tutorialStep + 1)}>{tutorialStep === TUTORIAL_STEPS.length - 1 ? "마침" : "다음"}</button>
              </div>
            </div>
          </>
        );
      })()}
      {showDeleteProject && sessionPath && (
        <div className="modal-backdrop" onClick={(event) => { if (event.target === event.currentTarget) { setShowDeleteProject(false); } }}>
          <div className="modal-card" role="dialog" aria-modal="true" aria-label="프로젝트 삭제 확인">
            <h2>프로젝트 삭제</h2>
            <p className="inspector-prompt">
              프로젝트 "{summaries.find((entry) => entry.path === sessionPath)?.title ?? sessionPath}" 폴더 안의 모든 데이터가 삭제됩니다.
            </p>
            <p className="path-readonly" title={sessionPath}>{sessionPath}</p>
            <p className="description">내보낸 복사본처럼 폴더 밖에 옮긴 파일은 그대로 남습니다. 이 작업은 되돌릴 수 없습니다.</p>
            <div className="row">
              <Button label="취소" variant="secondary" onClick={() => setShowDeleteProject(false)} />
              <Button label="삭제" variant="destructive" isDisabled={dev003Busy} onClick={() => void deleteCurrentProject()} />
            </div>
          </div>
        </div>
      )}
      {contextMenu && (() => {
        const job = jobs.find((entry) => entry.id === contextMenu.jobId);
        const att = job?.attempts.find((entry) => entry.n === contextMenu.attemptN) ?? null;
        if (!job || !att) {
          return null;
        }
        return (
          <>
            <div className="ctx-backdrop" onClick={() => setContextMenu(null)} />
            <div className="ctx-menu" role="menu" aria-label="이미지 메뉴" style={{ left: contextMenu.x, top: contextMenu.y }}>
              <button type="button" className="ctx-item" role="menuitem" onClick={() => { const opener = frameRefs.current[job.file_name] ?? undefined; setContextMenu(null); void openLightbox(job, att, opener); }}>크게 보기</button>
              <button type="button" className="ctx-item" role="menuitem" onClick={() => { setContextMenu(null); void openExplorer(contextMenu.rel); }}>탐색기에서 보기</button>
              <button type="button" className="ctx-item" role="menuitem" onClick={() => { setContextMenu(null); if (job.id) { void trashAttemptOf(job.id, att.n); } }}>휴지통으로 이동</button>
              <button type="button" className="ctx-item" role="menuitem" onClick={() => { setContextMenu(null); void copyArtifactPath(contextMenu.rel); }}>경로 복사</button>
            </div>
          </>
        );
      })()}
      {lightbox && (
        <div
          className="lightbox-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label="크게 보기"
          onClick={(event) => {
            if (event.target === event.currentTarget) {
              closeLightbox();
            }
          }}
        >
          <div className="lightbox-card">
            <div className="inspector-head">
              <h2>{lightbox.title}</h2>
              <button type="button" className="side-settings-btn" autoFocus onClick={closeLightbox}>닫기</button>
            </div>
            <img className="lightbox-img" src={lightbox.url} alt="크게 보기" />
            <p className="inspector-prompt">{lightbox.caption}</p>
          </div>
        </div>
      )}
      </main>
    </Theme>
  );
}

export default App;
