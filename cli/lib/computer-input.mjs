/** Whether `bundleIdentifier` is a Dure app's: the release, a channel or a
 * worktree build. `dure computer` sends no input to Dure's own windows. */
export function isDureAppBundle(bundleIdentifier) {
  return /^io\.hebbian\.ade(?:\.|$)/.test(String(bundleIdentifier || ""));
}

// One input transaction, also executed inside osascript's JavaScript runtime.
// The script includes isDureAppBundle so fixtures exercise the exact native flow.
export function performComputerInput(request, desktop) {
  var inputAttempted = false;
  var release;
  var foreground = request.sub === "activate" || request.foreground === true;
  function refuse(code, message) {
    var error = new Error(message);
    error.code = code;
    throw error;
  }
  // As isDureAppBundle. Checked on every observation, so a process that
  // becomes another program on the way is judged again.
  function requireNotDure(app) {
    if (request.sub === "tree" && !request.full) return;
    // Only a read answer counts: a process whose responsible app can't be
    // read gets nothing.
    if (typeof app.bundle !== "string" || typeof app.ownerBundle !== "string") {
      refuse("computer_identity_unavailable", "The app's process identity could not be verified.");
    }
    if (isDureAppBundle(app.bundle)) {
      refuse("computer_target_refused", "dure computer sends no input to Dure's own windows; ask the person to answer them.");
    }
    if (/^com\.apple\.WebKit\./.test(app.bundle)) {
      refuse("computer_target_refused", "dure computer sends input to an app, not to a WebKit helper process; select the app.");
    }
    // A process Dure is responsible for that is not an app of its own, such
    // as a view service drawing into Dure's window. An app a Dure terminal
    // started is a regular app (activation policy 0), bundled or not.
    if (isDureAppBundle(app.ownerBundle) && app.policy !== 0) {
      refuse("computer_target_refused", "dure computer sends no input to Dure's own windows; ask the person to answer them.");
    }
  }
  function requireTarget(target, observation) {
    if (!observation || observation.pid !== target.pid || observation.generation !== target.generation) {
      refuse("computer_target_changed", "The selected app exited or its process changed.");
    }
    requireNotDure(observation);
    return observation;
  }
  function requireInputTarget(target) {
    var observation = requireTarget(target, desktop.observe(target.pid));
    if (foreground && observation.frontmostPid !== target.pid) {
      refuse("computer_focus_changed", "The selected app no longer has keyboard focus.");
    }
    return observation;
  }
  // Only the frontmost app can be receiving the person's keyboard input.
  // Before sending anything, wait for a pause or an app switch. Once part
  // of a sequence has gone out, resuming could mix it into the person's edit.
  function yieldToTyping(target, observation, recheck) {
    var deadline = desktop.now() + 10000;
    var waited = false;
    while (observation.frontmostPid === target.pid && observation.keyboardIdleMs < 2000) {
      if (inputAttempted || desktop.now() >= deadline) {
        refuse("computer_focus_changed", "Someone is typing in this app. Check the field after they finish.");
      }
      desktop.wait(100);
      waited = true;
      observation = requireTarget(target, desktop.observe(target.pid));
    }
    if (waited && recheck) recheck();
    return observation;
  }
  try {
    var candidates = desktop.resolve(request);
    if (candidates.length === 0) {
      refuse("computer_app_not_running", "No running app matches the target. Open it first, then retry.");
    }
    if (candidates.length !== 1) {
      refuse("computer_app_ambiguous", "Several running apps match. Select one with --pid: " + candidates.map(function (app) { return app.pid; }).join(", ") + ".");
    }
    var target = candidates[0];
    if (!target.generation) refuse("computer_identity_unavailable", "The app's process identity could not be verified.");
    requireNotDure(target);
    var reading = request.sub === "tree" && !request.full;
    if (!reading) release = desktop.reserve(target.pid);
    var selected = requireTarget(target, desktop.observe(target.pid));
    if (!reading) yieldToTyping(target, selected);
    if (request.sub === "tree") {
      var tree = desktop.tree(request, target, function () {
        yieldToTyping(target, requireInputTarget(target));
        inputAttempted = true;
      });
      requireInputTarget(target);
      return { ok: true, pid: target.pid, action: request.sub, focusMode: "background", tree: tree };
    }
    if (foreground) {
      var deadline = desktop.now() + 5000;
      if (!desktop.activate(target)) {
        refuse("computer_activation_failed", "macOS refused to activate the selected app.");
      }
      while (true) {
        var observation = requireTarget(target, desktop.observe(target.pid));
        if (desktop.now() >= deadline) {
          refuse("computer_activation_timeout", "The selected app did not become active within 5 seconds.");
        }
        if (observation.frontmostPid === target.pid) break;
        desktop.wait(Math.max(0, Math.min(50, deadline - desktop.now())));
      }
    }
    requireInputTarget(target);
    if (request.sub !== "activate") {
      // The native adapter addresses events to this PID and repeats this
      // identity check between characters. Foreground mode also fences focus;
      // background mode lets the person continue using other apps. Never
      // activate as a fallback or replay an uncertain input.
      var activeBefore;
      desktop.send(request, target, function (recheck) {
        var observed = yieldToTyping(target, requireInputTarget(target), recheck);
        if (foreground && observed.frontmostPid !== target.pid) {
          refuse("computer_focus_changed", "The selected app no longer has keyboard focus.");
        }
        activeBefore = observed.frontmostPid === target.pid;
        inputAttempted = true;
      });
      var after = requireInputTarget(target);
      if ((request.sub === "press" || request.sub === "fill") && activeBefore === false && after.frontmostPid === target.pid) {
        refuse("computer_focus_changed", "The app came forward during the action.");
      }
    }
    return { ok: true, pid: target.pid, action: request.sub, inputAttempted: inputAttempted,
      focusMode: foreground ? "foreground" : "background" };
  } catch (error) {
    var code = error.code || "computer_native_error";
    var permissionFailure = code === "computer_permission_denied" || code === "computer_permission_prompt_open";
    if (inputAttempted && !permissionFailure) code = "computer_input_unconfirmed";
    var message = String(error.message || error);
    if (inputAttempted && !permissionFailure) {
      if (request.sub === "tree") {
        message = "Full accessibility for " + (request.app || "PID " + request.pid) + " may stay on until the app quits. " + message;
      } else if (request.sub === "press" || request.sub === "fill") {
        message = message.replace(/\.$/, "") + ", so inspect the app before retrying.";
      } else {
        message = "Input may already have been sent. Re-observe the app before retrying. " + message;
      }
    }
    return {
      ok: false,
      error: {
        code: code,
        message: message,
        inputMayHaveBeenSent: inputAttempted,
      },
    };
  } finally {
    if (release) release();
  }
}
