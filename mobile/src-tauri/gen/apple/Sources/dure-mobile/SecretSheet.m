// One transient native sheet. Only its non-secret description comes from JSON.
#import <UIKit/UIKit.h>
#import <time.h>

extern void dure_secret_finished(uint64_t, const char *, int64_t, const uint8_t *, size_t);
extern void dure_secret_background(void);

// Include sleep when advancing the computer's preview clock.
static NSTimeInterval elapsedSeconds(void) {
    return clock_gettime_nsec_np(CLOCK_MONOTONIC) / 1e9;
}

static NSString *characterProblem(NSString *text) {
    BOOL control = NO;
    for (NSUInteger i = 0; i < text.length; i++) {
        unichar c = [text characterAtIndex:i];
        if (c == '\r' || c == '\n' || c == 0x2028 || c == 0x2029) return @"valueLines";
        if (c < 32 || (c >= 127 && c <= 159)) control = YES;
    }
    return control ? @"valueControl" : nil;
}

@interface DureSecureField : UITextField
@end
@implementation DureSecureField
- (NSUndoManager *)undoManager { return nil; }
- (BOOL)canPerformAction:(SEL)action withSender:(id)sender {
    return action == @selector(paste:) && [super canPerformAction:action withSender:sender];
}
@end

@interface DureSecretSheet : UIViewController <UITextFieldDelegate>
@property(nonatomic) uint64_t request;
@property(nonatomic, copy) NSDictionary *sheet;
@property(nonatomic, strong) UIStackView *stack;
@property(nonatomic, strong) UITextField *value;
@property(nonatomic, strong) UITextField *label;
@property(nonatomic, strong) UISegmentedControl *life;
@property(nonatomic, strong) UIDatePicker *date;
@property(nonatomic, strong) UILabel *scope;
@property(nonatomic) NSTimeInterval opened;
@property(nonatomic, strong) UILabel *problem;
@property(nonatomic, copy) NSString *pasteProblem;
@property(nonatomic, strong) UIButton *give;
@property(nonatomic, strong) UIView *cover;
@end

@implementation DureSecretSheet
- (UILabel *)line:(NSString *)text {
    UILabel *line = [UILabel new];
    line.text = text;
    line.numberOfLines = 0;
    line.lineBreakMode = NSLineBreakByWordWrapping;
    line.font = [UIFont preferredFontForTextStyle:UIFontTextStyleSubheadline];
    line.adjustsFontForContentSizeCategory = YES;
    line.textColor = UIColor.secondaryLabelColor;
    [self.stack addArrangedSubview:line];
    return line;
}

- (UITextField *)field:(NSString *)hint secure:(BOOL)secure {
    UITextField *field = secure ? [DureSecureField new] : [UITextField new];
    field.secureTextEntry = secure;
    // A single-use input never asks the system to save a login.
    field.textContentType = UITextContentTypeOneTimeCode;
    field.autocorrectionType = UITextAutocorrectionTypeNo;
    field.spellCheckingType = UITextSpellCheckingTypeNo;
    field.smartQuotesType = UITextSmartQuotesTypeNo;
    field.smartDashesType = UITextSmartDashesTypeNo;
    field.smartInsertDeleteType = UITextSmartInsertDeleteTypeNo;
    field.autocapitalizationType = UITextAutocapitalizationTypeNone;
    field.delegate = self;
    [field addTarget:self action:@selector(edited) forControlEvents:UIControlEventEditingChanged];
    field.attributedPlaceholder = [[NSAttributedString alloc] initWithString:hint
        attributes:@{NSForegroundColorAttributeName:UIColor.secondaryLabelColor}];
    field.accessibilityLabel = hint;
    field.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
    field.adjustsFontForContentSizeCategory = YES;
    field.borderStyle = UITextBorderStyleRoundedRect;
    [field.heightAnchor constraintGreaterThanOrEqualToConstant:46].active = YES;
    [self.stack addArrangedSubview:field];
    return field;
}

- (UIButton *)button:(NSString *)title action:(SEL)action {
    UIButton *button = [UIButton buttonWithType:UIButtonTypeSystem];
    [button setTitle:title forState:UIControlStateNormal];
    button.tintColor = UIColor.labelColor;
    button.titleLabel.font = [UIFont preferredFontForTextStyle:UIFontTextStyleHeadline];
    button.titleLabel.adjustsFontForContentSizeCategory = YES;
    button.titleLabel.numberOfLines = 0;
    [button.heightAnchor constraintGreaterThanOrEqualToConstant:46].active = YES;
    [button addTarget:self action:action forControlEvents:UIControlEventTouchUpInside];
    [self.stack addArrangedSubview:button];
    return button;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = [UIColor colorWithWhite:0.09 alpha:1];
    UIScrollView *scroll = [UIScrollView new];
    scroll.translatesAutoresizingMaskIntoConstraints = NO;
    scroll.keyboardDismissMode = UIScrollViewKeyboardDismissModeInteractive;
    [self.view addSubview:scroll];
    self.stack = [UIStackView new];
    self.stack.axis = UILayoutConstraintAxisVertical;
    self.stack.spacing = 12;
    self.stack.translatesAutoresizingMaskIntoConstraints = NO;
    [scroll addSubview:self.stack];
    UILayoutGuide *safe = self.view.safeAreaLayoutGuide;
    UILayoutGuide *content = scroll.contentLayoutGuide;
    [NSLayoutConstraint activateConstraints:@[
        [scroll.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor],
        [scroll.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor],
        [scroll.topAnchor constraintEqualToAnchor:safe.topAnchor],
        [scroll.bottomAnchor constraintEqualToAnchor:self.view.keyboardLayoutGuide.topAnchor],
        [self.stack.topAnchor constraintEqualToAnchor:content.topAnchor constant:12],
        [self.stack.bottomAnchor constraintEqualToAnchor:content.bottomAnchor constant:-16],
        [self.stack.leadingAnchor constraintEqualToAnchor:content.leadingAnchor constant:16],
        [self.stack.trailingAnchor constraintEqualToAnchor:content.trailingAnchor constant:-16],
        [self.stack.widthAnchor constraintEqualToAnchor:scroll.frameLayoutGuide.widthAnchor constant:-32]
    ]];
    NSDictionary *words = self.sheet[@"words"], *preview = self.sheet[@"preview"], *card = preview[@"card"];
    UILabel *title = [self line:card[@"label"] ?: words[@"title"]];
    title.font = [UIFont preferredFontForTextStyle:UIFontTextStyleHeadline];
    title.textColor = UIColor.labelColor;
    NSString *computer = self.sheet[@"computer"];
    [self line:card ? [NSString stringWithFormat:@"%@ · %@", preview[@"agent"], computer] : computer];
    NSNotificationCenter *notifications = NSNotificationCenter.defaultCenter;
    // Submission outlives the sheet. Keep observing after its dismissal.
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        for (NSString *event in @[UIApplicationWillResignActiveNotification, UISceneWillDeactivateNotification]) {
            [notifications addObserverForName:event object:nil queue:nil usingBlock:^(NSNotification *note) {
                (void)note;
                dure_secret_background();
            }];
        }
    });
    for (NSString *event in @[UIApplicationWillResignActiveNotification, UISceneWillDeactivateNotification]) {
        [notifications addObserver:self selector:@selector(leave:) name:event object:nil];
    }
    [notifications addObserver:self selector:@selector(returned:) name:UISceneDidActivateNotification object:nil];
    [notifications addObserver:self selector:@selector(returned:) name:UIApplicationDidBecomeActiveNotification object:nil];
    if (!card) {
        NSDictionary *reasons = @{@"permission_required":@"permission", @"no_room":@"full", @"settled_card":@"settled"};
        NSString *elsewhere = computer.length ?
            [words[@"elsewhere"] stringByReplacingOccurrencesOfString:@"{computer}" withString:computer] :
            words[@"elsewhereUnnamed"];
        NSString *reason = reasons[preview[@"reason"]];
        [self line:reason ? words[reason] : elsewhere];
        [self button:words[@"close"] action:@selector(cancel)];
        return;
    }
    if (card[@"command"]) {
        UILabel *command = [self line:card[@"command"]];
        command.lineBreakMode = NSLineBreakByCharWrapping;
        command.font = [[UIFontMetrics defaultMetrics] scaledFontForFont:
            [UIFont monospacedSystemFontOfSize:14 weight:UIFontWeightRegular]];
        command.textColor = UIColor.labelColor;
        [self line:[words[@"folder"] stringByReplacingOccurrencesOfString:@"{folder}" withString:card[@"folder"]]];
        [self line:[words[@"command"] stringByReplacingOccurrencesOfString:@"{name}" withString:card[@"name"]]];
    } else {
        self.label = [self field:words[@"label"] secure:NO];
        [self line:words[@"visible"]];
    }
    if ([preview[@"until"] boolValue]) {
        [self line:words[@"restart"]];
        self.opened = elapsedSeconds();
        self.life = [[UISegmentedControl alloc] initWithItems:@[words[@"once"], words[@"until"]]];
        self.life.selectedSegmentIndex = 0;
        [self.life addTarget:self action:@selector(lifetime) forControlEvents:UIControlEventValueChanged];
        [self.stack addArrangedSubview:self.life];
        self.date = [UIDatePicker new];
        self.date.datePickerMode = UIDatePickerModeDateAndTime;
        self.date.preferredDatePickerStyle = UIDatePickerStyleCompact;
        NSDate *now = [NSDate dateWithTimeIntervalSince1970:[preview[@"nowMs"] doubleValue] / 1000];
        self.date.minimumDate = now;
        self.date.maximumDate = [now dateByAddingTimeInterval:7 * 24 * 60 * 60];
        self.date.locale = [NSLocale localeWithLocaleIdentifier:words[@"language"]];
        self.date.date = [NSDate dateWithTimeIntervalSince1970:floor(now.timeIntervalSince1970 / 60) * 60 + 3600];
        [self.date addTarget:self action:@selector(lifetime) forControlEvents:UIControlEventValueChanged];
        [self.stack addArrangedSubview:self.date];
    }
    self.scope = [self line:@""];
    self.value = [self field:words[@"placeholder"] secure:YES];
    self.problem = [self line:@""];
    self.problem.hidden = YES;
    self.give = [self button:words[@"giveOnce"] action:@selector(submit)];
    self.give.backgroundColor = [UIColor colorWithWhite:0.9 alpha:1];
    self.give.layer.cornerRadius = 10;
    [self.give setTitleColor:self.view.backgroundColor forState:UIControlStateNormal];
    [self button:words[@"cancel"] action:@selector(cancel)];
    [self edited];
    [self lifetime];
    [notifications addObserver:self selector:@selector(captureChanged:) name:UIScreenCapturedDidChangeNotification object:nil];
    [self captureChanged:nil];
}

- (NSTimeInterval)remaining {
    return [self.date.date timeIntervalSinceDate:self.date.minimumDate] - (elapsedSeconds() - self.opened);
}

- (NSString *)timedTitle {
    NSDictionary *words = self.sheet[@"words"];
    NSDateFormatter *format = [NSDateFormatter new];
    format.locale = self.date.locale;
    [format setLocalizedDateFormatFromTemplate:@"MMMdjm"];
    NSString *title = [words[@"giveUntil"] stringByReplacingOccurrencesOfString:@"{time}" withString:[format stringFromDate:self.date.date]];
    CGFloat width = [title sizeWithAttributes:@{NSFontAttributeName:self.give.titleLabel.font}].width;
    return width <= self.view.bounds.size.width - 56 ? title : words[@"giveUntilThen"];
}

- (void)lifetime {
    BOOL timed = self.life.selectedSegmentIndex == 1;
    self.date.hidden = !timed;
    NSDictionary *words = self.sheet[@"words"];
    NSString *scope = self.label ? words[@"onceFor"] : @"";
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(lifetime) object:nil];
    if (timed) {
        NSTimeInterval left = self.remaining;
        scope = words[@"invalidTime"];
        if (left > 0) {
            NSDateFormatter *format = [NSDateFormatter new];
            format.locale = self.date.locale;
            format.dateStyle = NSDateFormatterMediumStyle;
            format.timeStyle = NSDateFormatterShortStyle;
            scope = [words[self.label ? @"untilAny" : @"untilFor"] stringByReplacingOccurrencesOfString:@"{time}"
                withString:[format stringFromDate:self.date.date]];
            [self performSelector:@selector(lifetime) withObject:nil afterDelay:left];
        }
    }
    self.scope.text = [scope stringByReplacingOccurrencesOfString:@"{agent}" withString:self.sheet[@"preview"][@"agent"]];
    self.scope.hidden = !scope.length;
    [self.give setTitle:timed && self.label ? self.timedTitle : words[@"giveOnce"] forState:UIControlStateNormal];
    [self edited];
}

- (void)viewDidDisappear:(BOOL)animated {
    [super viewDidDisappear:animated];
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(lifetime) object:nil];
}

- (void)viewWillLayoutSubviews {
    [super viewWillLayoutSubviews];
    if (self.label && self.life.selectedSegmentIndex == 1 && ![self.give.currentTitle isEqual:self.timedTitle]) {
        [self.give setTitle:self.timedTitle forState:UIControlStateNormal];
    }
    self.stack.spacing = self.view.bounds.size.width <= 340 ? 4 : 12;
}

- (void)viewDidAppear:(BOOL)animated {
    [super viewDidAppear:animated];
    [self captureChanged:nil];
}

- (void)edited {
    if (self.value.hidden) {
        self.give.enabled = NO;
        self.problem.text = self.sheet[@"words"][@"recording"];
        self.problem.hidden = NO;
        return;
    }
    NSString *text = self.value.text;
    NSString *problem = nil;
    if (text.length) {
        problem = self.pasteProblem ?: characterProblem(text);
        NSUInteger bytes = [text lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
        if (!problem && bytes < 4) problem = @"valueShort";
        if (!problem && bytes > 4096) problem = @"valueLong";
    } else {
        self.pasteProblem = nil;
    }
    self.give.enabled = (self.life.selectedSegmentIndex != 1 || self.remaining > 0) && text.length && !problem && (!self.label || self.label.hasText);
    self.give.alpha = self.give.enabled ? 1 : 0.5;
    self.problem.hidden = !problem;
    self.problem.text = problem ? self.sheet[@"words"][problem] : @"";
}

- (void)clear {
    self.value.text = @"";
    [self edited];
}

- (void)captureChanged:(NSNotification *)note {
    if (!self.value) return;
    UIScreen *screen = self.view.window.windowScene.screen;
    [self setCaptured:!screen || screen.isCaptured || screen.mirroredScreen != nil];
}

- (void)setCaptured:(BOOL)captured {
    if (captured) {
        [self clear];
        [self.value resignFirstResponder];
    }
    self.value.hidden = captured;
    self.give.hidden = captured;
    [self edited];
}

- (void)leave:(NSNotification *)note {
    if (self.cover) return;
    [self clear];
    [self.view endEditing:YES];
    self.cover = [[UIView alloc] initWithFrame:self.view.bounds];
    self.cover.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    self.cover.backgroundColor = self.view.backgroundColor;
    [self.view addSubview:self.cover];
}

- (void)returned:(NSNotification *)note {
    if (self.cover) [self cancel];
}

- (void)cancel {
    if (!self.request) return;
    dure_secret_finished(self.request, NULL, 0, NULL, 0);
    [self close];
}

- (void)close {
    self.request = 0;
    [self clear];
    [self dismissViewControllerAnimated:NO completion:nil];
}

- (void)dealloc {
    if (_request) dure_secret_finished(_request, NULL, 0, NULL, 0);
}

- (BOOL)textField:(UITextField *)field shouldChangeCharactersInRange:(NSRange)range replacementString:(NSString *)text {
    if (field != self.value) return YES;
    NSString *problem = characterProblem(text);
    if (problem || self.pasteProblem) {
        // A one-line field can silently join pasted lines. Block that whole
        // entry, even if UIKit normalizes it, and replace it on the next edit.
        self.pasteProblem = problem;
        field.text = text;
        [self edited];
        return NO;
    }
    return YES;
}

- (void)submit {
    [self lifetime];
    [self captureChanged:nil];
    if (self.cover || self.value.hidden || !self.request || !self.give.enabled) return;
    uint8_t bytes[4096];
    CFStringRef text = CFBridgingRetain(self.value.text ?: @"");
    CFIndex count = CFStringGetLength(text), length = 0;
    CFIndex converted = CFStringGetBytes(text, CFRangeMake(0, count), kCFStringEncodingUTF8,
        0, false, bytes, sizeof(bytes), &length);
    CFRelease(text);
    [self clear];
    if (converted != count || length < 4) {
        memset_s(bytes, sizeof(bytes), 0, sizeof(bytes));
        return;
    }
    int64_t until = self.life.selectedSegmentIndex == 1 ? llround(self.date.date.timeIntervalSince1970 * 1000) : 0;
    dure_secret_finished(self.request, self.label.text.UTF8String, until, bytes, length);
    memset_s(bytes, sizeof(bytes), 0, sizeof(bytes));
    [self close];
}
@end

void dure_present_secret(UIViewController *over, uint64_t request, const uint8_t *json, size_t length) {
    NSDictionary *sheet = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json length:length]
        options:0 error:nil];
    if (!sheet || over.presentedViewController || !over.view.window ||
        over.view.window.windowScene.activationState != UISceneActivationStateForegroundActive) {
        dure_secret_finished(request, NULL, 0, NULL, 0);
        return;
    }
    DureSecretSheet *controller = [DureSecretSheet new];
    controller.sheet = sheet;
    controller.request = request;
    controller.modalPresentationStyle = UIModalPresentationPageSheet;
    controller.modalInPresentation = YES;
    controller.overrideUserInterfaceStyle = UIUserInterfaceStyleDark;
    [over presentViewController:controller animated:YES completion:nil];
}

extern void dure_secret_presenter(void (*)(UIViewController *, uint64_t, const uint8_t *, size_t));

// The Rust library is also linked on its own, without this file, so it can't
// name dure_present_secret. The app hands the sheet over as it loads.
__attribute__((constructor)) static void dure_secret_register(void) {
    dure_secret_presenter(dure_present_secret);
}
