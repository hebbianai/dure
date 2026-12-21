// JXA. A short-lived, click-through picture at an AX control. Never touch
// NSCursor's current cursor, change the key window or activate an application.
export function showMacPointer(point, name) {
  var app = $.NSApplication.sharedApplication;
  app.setActivationPolicy(1); // accessory
  var label = $.NSTextField.labelWithString($(name));
  label.font = $.NSFont.boldSystemFontOfSize(12);
  label.textColor = $.NSColor.whiteColor;
  label.sizeToFit;
  var width = Math.min(260, Number(label.frame.size.width) + 20);
  var height = 44;
  // AX is top-down from the main screen. AppKit is bottom-up.
  var x = point.x;
  var y = $.NSScreen.screens.firstObject.frame.size.height - point.y - height;
  var frame = $.NSMakeRect(x, y, width + 16, height);
  var panel = $.NSPanel.alloc.initWithContentRectStyleMaskBackingDefer(frame, 128, 2, false);
  panel.ignoresMouseEvents = true;
  panel.becomesKeyOnlyIfNeeded = true;
  panel.hidesOnDeactivate = false;
  panel.opaque = false;
  panel.backgroundColor = $.NSColor.clearColor;
  panel.hasShadow = false;
  panel.level = $.NSFloatingWindowLevel;
  panel.animationBehavior = 2; // NSWindowAnimationBehaviorNone
  var arrow = $.NSImageView.alloc.initWithFrame($.NSMakeRect(0, 18, 20, 26));
  arrow.image = $.NSCursor.arrowCursor.image;
  panel.contentView.addSubview(arrow);
  var badge = $.NSView.alloc.initWithFrame($.NSMakeRect(16, 0, width, 24));
  badge.wantsLayer = true;
  badge.layer.cornerRadius = 7;
  badge.layer.backgroundColor = $.NSColor.colorWithSRGBRedGreenBlueAlpha(0.15, 0.28, 0.72, 0.96).CGColor;
  label.frame = $.NSMakeRect(9, 4, width - 18, 16);
  badge.addSubview(label);
  panel.contentView.addSubview(badge);
  panel.setFrameOrigin(frame.origin);
  panel.orderFrontRegardless;
  panel.displayIfNeeded;
  return function () { panel.orderOut(null); };
}
