// ご意見・ご要望・お問い合わせフォーム
// 画面に出す文字はすべて textContent で入れる（innerHTML は使わない = XSS 対策）
(function () {
  "use strict";
  var form = document.getElementById("contact-form");
  if (!form) return;

  var api = form.getAttribute("data-api");
  var button = document.getElementById("submit");
  var status = document.getElementById("status");
  var message = form.elements.message;
  var count = document.getElementById("count");
  var formBody = document.getElementById("form-body");
  var widget = form.querySelector(".cf-turnstile");

  // Turnstile のコールバック（api.js より先にこのファイルが実行されるよう、両方 defer で読み込む）
  // 確認が終わったらチェック欄を隠す（「成功しました！」を残さない）
  window.fudeyaTurnstileOk = function () {
    if (widget) widget.hidden = true;
  };
  // 操作が必要な確認（チェック欄）が出るときだけ、見えるようにする
  window.fudeyaTurnstileShow = function () {
    if (widget) widget.hidden = false;
  };
  var again = document.getElementById("again");
  var MAX = 2000;

  var FIELD_ERRORS = {
    kind: "種別を選んでください。",
    name: "お名前は50文字以内で入力してください。",
    email: "メールアドレスの形式が正しくありません。",
    message: "内容を入力してください（2000文字まで）。"
  };

  function length(s) {
    return Array.from(s).length;
  }

  function updateCount() {
    var n = length(message.value.trim());
    count.textContent = n + " / " + MAX;
    count.classList.toggle("over", n > MAX);
  }
  message.addEventListener("input", updateCount);
  updateCount();

  function setError(name, text) {
    var el = document.getElementById("e-" + name);
    var input = form.elements[name];
    if (el) el.textContent = text || "";
    if (input && input.setAttribute) {
      if (text) input.setAttribute("aria-invalid", "true");
      else input.removeAttribute("aria-invalid");
    }
  }

  function clearErrors() {
    ["name", "email", "message"].forEach(function (n) { setError(n, ""); });
  }

  function showStatus(kind, text) {
    status.className = "status " + kind;
    status.textContent = text;
  }

  function validate(data) {
    var bad = [];
    if (length(data.name) > 50) bad.push("name");
    if (data.email && !/^[^\s@<>(),;:"\[\]\\]+@[^\s@<>(),;:"\[\]\\]+\.[^\s@<>(),;:"\[\]\\]+$/.test(data.email)) bad.push("email");
    var n = length(data.message);
    if (n === 0 || n > MAX) bad.push("message");
    return bad;
  }

  function resetTurnstile() {
    if (window.turnstile) {
      if (widget) widget.hidden = false;
      try { window.turnstile.reset(); } catch (e) { /* ignore */ }
    }
  }

  form.addEventListener("submit", function (ev) {
    ev.preventDefault();
    clearErrors();
    status.textContent = "";

    var fd = new FormData(form);
    var data = {
      kind: String(fd.get("kind") || ""),
      name: String(fd.get("name") || "").trim(),
      email: String(fd.get("email") || "").trim(),
      message: String(fd.get("message") || "").trim(),
      website: String(fd.get("website") || ""),
      "cf-turnstile-response": String(fd.get("cf-turnstile-response") || "")
    };

    var bad = validate(data);
    if (bad.length) {
      bad.forEach(function (n) { setError(n, FIELD_ERRORS[n]); });
      form.elements[bad[0]].focus();
      return;
    }
    if (!data["cf-turnstile-response"]) {
      showStatus("ng", "準備中です。数秒待ってから、もう一度「送信する」を押してください。");
      return;
    }

    button.disabled = true;
    button.textContent = "送信しています…";
    var ctrl = new AbortController();
    var timer = setTimeout(function () { ctrl.abort(); }, 20000);
    var sent = false;

    fetch(api, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(data),
      signal: ctrl.signal,
      credentials: "omit"
    })
      .then(function (res) {
        return res.json().catch(function () { return {}; }).then(function (body) {
          return { status: res.status, body: body };
        });
      })
      .then(function (r) {
        if (r.status === 200 && r.body.ok) {
          // 送信できたら入力欄と Turnstile を隠す。ここで Turnstile をリセットすると、
          // 短時間の再確認で「ロボットではありません」のチェックが出てしまうため、リセットしない。
          sent = true;
          form.reset();
          updateCount();
          formBody.hidden = true;
          showStatus("ok", "送信しました。ありがとうございます。受付番号: " + String(r.body.receipt || ""));
          again.hidden = false;
          return;
        }
        if (r.status === 400 && Array.isArray(r.body.fields)) {
          r.body.fields.forEach(function (n) { if (FIELD_ERRORS[n]) setError(n, FIELD_ERRORS[n]); });
          showStatus("ng", "入力内容をご確認ください。");
        } else if (r.status === 403) {
          showStatus("ng", "確認に失敗しました。もう一度「送信する」を押してください。");
        } else if (r.status === 429) {
          showStatus("ng", "短い時間に何度も送信されています。10分ほど時間をおいてからお試しください。");
        } else if (r.status === 413) {
          showStatus("ng", "内容が長すぎます。2000文字以内にしてください。");
        } else {
          showStatus("ng", "ただいま送信できません。時間をおいてから、もう一度お試しください。");
        }
      })
      .catch(function () {
        showStatus("ng", "通信できませんでした。インターネットの接続を確認して、時間をおいてからもう一度お試しください。");
      })
      .finally(function () {
        clearTimeout(timer);
        button.disabled = false;
        button.textContent = "送信する";
        // トークンは1回しか使えないので、送り直すとき（エラーのとき）だけ取り直す
        if (!sent) resetTurnstile();
      });
  });

  // 「もう1件送る」: ページを読み込み直して、新しい確認から始める
  document.getElementById("again-btn").addEventListener("click", function () {
    location.reload();
  });
})();
