// scripts/qa/mobile-simulator-smoke.mjs --secret-sheet. The only bridge is
// the test recipient below. No network, clipboard or real paired device.
#import "../src-tauri/gen/apple/Sources/dure-mobile/SecretSheet.m"

static NSString *marker;
static BOOL received;
static NSUInteger backgroundEvents;
void dure_secret_background(void) {
    ++backgroundEvents;
}
// A failed check reports just its line number, never the input or paths.
static void report(NSInteger line) {
    NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/check"];
    [@(line).stringValue writeToFile:path atomically:YES encoding:NSUTF8StringEncoding error:nil];
}
#define require(condition) do { if (!(condition)) { report(__LINE__); abort(); } } while (0)

void dure_secret_finished(uint64_t request, const char *label, int64_t until, const uint8_t *bytes, size_t n) {
    require(!label && !until);
    if (request == 3) {
        require(!bytes && !n);
    } else {
        require(request == 1 || request == 2);
        NSData *expected = [marker dataUsingEncoding:NSUTF8StringEncoding];
        require(n == expected.length && memcmp(expected.bytes, bytes, n) == 0);
        // Request 2 loses its receipt. The UI must already be empty.
        received = request == 1;
    }
}

static void checkStorage(void) {
    NSString *home = NSHomeDirectory();
    NSFileManager *files = NSFileManager.defaultManager;
    NSDirectoryEnumerator *entries = [files enumeratorAtPath:home];
    NSUInteger scanned = 0;
    for (NSString *path in entries) {
        if (![entries.fileAttributes[NSFileType] isEqual:NSFileTypeRegular]) continue;
        NSData *file = [NSData dataWithContentsOfFile:[home stringByAppendingPathComponent:path]];
        require(file != nil);
        for (NSNumber *format in @[@(NSUTF8StringEncoding), @(NSUTF16LittleEndianStringEncoding), @(NSUTF16BigEndianStringEncoding)]) {
            NSData *needle = [marker dataUsingEncoding:format.unsignedIntegerValue];
            require([file rangeOfData:needle options:0 range:NSMakeRange(0, file.length)].location == NSNotFound);
        }
        ++scanned;
    }
    require(scanned > 0);
}

@interface QAApp : UIResponder <UIApplicationDelegate>
@end
@interface Fixture : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end
@implementation QAApp
- (UISceneConfiguration *)application:(UIApplication *)app configurationForConnectingSceneSession:(UISceneSession *)session
    options:(UISceneConnectionOptions *)options {
    UISceneConfiguration *config = [[UISceneConfiguration alloc] initWithName:nil sessionRole:session.role];
    config.delegateClass = Fixture.class;
    return config;
}
@end
@implementation Fixture
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = [UIViewController new];
    self.window.overrideUserInterfaceStyle = UIUserInterfaceStyleDark;
    [UIView setAnimationsEnabled:NO];
    [self.window makeKeyAndVisible];
    report(-1);
    // A headless simulator need not become the frontmost window.
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{ [self run]; });
}
- (void)capture:(NSString *)state width:(NSNumber *)width language:(NSString *)lang words:(NSDictionary *)words {
    NSString *dir = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents"];
    NSDictionary *asked = @{@"label":@"Example only", @"name":@"EXAMPLE", @"command":@"example check --folder ./project/preview --report summary", @"folder":@"/project/examples/preview"};
    UIViewController *parent = self.window.rootViewController;
    static NSInteger rendered;
    report(-(++rendered * 10));
    BOOL shortOffer = [state isEqual:@"once"] || [state isEqual:@"until"];
    BOOL offer = shortOffer || [state isEqual:@"invalid"] || [state isEqual:@"until-long"];
    BOOL invalid = [state hasPrefix:@"invalid"];
    BOOL timed = invalid || [state hasPrefix:@"until"];
    BOOL picker = offer || timed || [state isEqual:@"review"];
    NSString *agent = picker && !shortOffer ? @"release-review-and-publishing-assistant" : @"login-fix";
    BOOL refused = [state isEqual:@"reason"];
    NSDictionary *preview = refused ? @{@"reason":@"permission_required"} :
        @{@"agent":agent, @"card":offer ? @{@"kind":@"offer"} : asked, @"until":@(picker), @"nowMs":@1800000000000};
    DureSecretSheet *controller = [DureSecretSheet new];
    controller.sheet = @{@"preview":preview, @"words":words, @"computer":@"Work computer"};
    [parent addChildViewController:controller];
    controller.view.frame = CGRectMake(0, 0, width.doubleValue, width.intValue == 390 ? 844 : 568);
    [parent.view addSubview:controller.view];
    [controller didMoveToParentViewController:parent];
    report(-(rendered * 10 + 1));
    [controller captureChanged:nil];
    UILabel *recipient = (UILabel *)controller.stack.arrangedSubviews[1];
    require([recipient.text isEqual:refused ? @"Work computer" : [agent stringByAppendingString:@" · Work computer"]]);
    controller.date.locale = [NSLocale localeWithLocaleIdentifier:lang];
    if (timed) controller.life.selectedSegmentIndex = 1;
    if (invalid) controller.date.date = controller.date.minimumDate;
    if (offer) {
        controller.label.text = @"Example only";
        require(controller.date.minimumDate.timeIntervalSince1970 == 1800000000);
        require(controller.date.maximumDate.timeIntervalSince1970 == 1800000000 + 7 * 86400);
    }
    if (!refused) [controller lifetime];
    report(-(rendered * 10 + 2));
    if (refused) require(!controller.value && !controller.give);
    else require(controller.value.secureTextEntry && !controller.value.hidden &&
        !controller.give.enabled && controller.problem.hidden);
    if ([state isEqual:@"storage"]) {
        [self checkEntry:controller];
    } else {
        if ([state isEqual:@"check"]) {
            // A single placeholder dot takes three bytes. No test marker
            // or credential is ever used for a design capture.
            controller.value.text = @"•";
            [controller.value sendActionsForControlEvents:UIControlEventEditingChanged];
            require(controller.value.hasText && !controller.give.enabled && !controller.problem.hidden);
            require([controller.problem.text isEqual:words[@"valueShort"]]);
        }
        if ([state isEqual:@"dots"]) {
            controller.value.text = @"••••••••";
            [controller.value sendActionsForControlEvents:UIControlEventEditingChanged];
            require(controller.value.hasText && controller.give.enabled && controller.problem.hidden);
        }
        [controller.view layoutIfNeeded];
        if (timed && offer) {
            NSDateFormatter *clock = [NSDateFormatter new];
            clock.locale = [NSLocale localeWithLocaleIdentifier:lang];
            [clock setLocalizedDateFormatFromTemplate:@"MMMdjm"];
            NSString *title = [words[@"giveUntil"] stringByReplacingOccurrencesOfString:@"{time}"
                withString:[clock stringFromDate:controller.date.date]];
            CGFloat measured = [title sizeWithAttributes:@{NSFontAttributeName:controller.give.titleLabel.font}].width;
            require([controller.give.currentTitle isEqual:measured <= width.doubleValue - 56 ? title : words[@"giveUntilThen"]]);
            require(CGRectGetHeight(controller.give.titleLabel.bounds) <= ceil(controller.give.titleLabel.font.lineHeight));
        } else if (!refused) require([controller.give.currentTitle isEqual:words[@"giveOnce"]]);
        if (picker) {
            require([controller.stack.arrangedSubviews containsObject:controller.life]);
            if (invalid) require([controller.scope.text isEqual:words[@"invalidTime"]]);
            else if (timed || offer) require([controller.scope.text containsString:agent]);
            controller.value.text = @"••••••••";
            [controller edited];
            require(controller.give.enabled == !invalid);
            [controller.view layoutIfNeeded];
        }
        report(-(rendered * 10 + 3));
        UIView *last = controller.stack.arrangedSubviews.lastObject;
        CGRect button = [last convertRect:last.bounds toView:controller.view];
        UIScrollView *scroll = (UIScrollView *)controller.stack.superview;
        if (picker && !shortOffer) {
            [scroll scrollRectToVisible:[last convertRect:last.bounds toView:scroll] animated:NO];
            button = [last convertRect:last.bounds toView:controller.view];
        }
        if (CGRectGetMaxY(button) > CGRectGetHeight(controller.view.bounds)) {
            // Report the case number and the overflow in points.
            report(1000000 + rendered * 1000 + ceil(CGRectGetMaxY(button) - CGRectGetHeight(controller.view.bounds)));
            abort();
        }
        scroll.contentOffset = CGPointZero;
        UIGraphicsImageRenderer *renderer = [[UIGraphicsImageRenderer alloc] initWithBounds:controller.view.bounds];
        NSData *png = [renderer PNGDataWithActions:^(UIGraphicsImageRendererContext *context) {
            [controller.view drawViewHierarchyInRect:controller.view.bounds afterScreenUpdates:YES];
        }];
        NSString *name = [NSString stringWithFormat:@"%@-%@-%@.png", state, width, lang];
        require([png writeToFile:[dir stringByAppendingPathComponent:name] atomically:YES]);
        if (picker && scroll.contentSize.height > scroll.bounds.size.height) {
            [scroll scrollRectToVisible:[last convertRect:last.bounds toView:scroll] animated:NO];
            NSData *bottom = [renderer PNGDataWithActions:^(UIGraphicsImageRendererContext *context) {
                [controller.view drawViewHierarchyInRect:controller.view.bounds afterScreenUpdates:YES];
            }];
            require([bottom writeToFile:[dir stringByAppendingPathComponent:[@"lower-" stringByAppendingString:name]] atomically:YES]);
        }
        report(-(rendered * 10 + 4));
        [controller clear];
        if (offer) {
            [controller setCaptured:YES];
            [controller.label sendActionsForControlEvents:UIControlEventEditingChanged];
            require(controller.value.hidden && controller.give.hidden && !controller.problem.hidden);
            require([controller.problem.text isEqual:words[@"recording"]]);
            [controller setCaptured:NO];
            require(!controller.value.hidden && !controller.give.enabled && controller.problem.hidden);
        }
    }
    [controller willMoveToParentViewController:nil];
    [controller.view removeFromSuperview];
    [controller removeFromParentViewController];
}
- (void)checkEntry:(DureSecretSheet *)controller {
    NSString *sample = NSUUID.UUID.UUIDString;
    NSDictionary *cases = @{
        @"valueControl":[sample stringByAppendingString:@"\t"],
        @"valueLines":[sample stringByAppendingString:@"\n"],
        @"valueLong":[sample stringByPaddingToLength:4097 withString:sample startingAtIndex:0],
        @"valueShort":[sample substringToIndex:3],
    };
    controller.request = 4;
    for (NSUInteger length = 0; length <= 4; ++length) {
        controller.value.text = [sample substringToIndex:length];
        [controller.value sendActionsForControlEvents:UIControlEventEditingChanged];
        require(controller.give.enabled == (length == 4));
        require(controller.problem.hidden == (length == 0 || length == 4));
    }
    [controller clear];
    for (NSString *reason in cases) {
        // The delegate sees a paste before a one-line field normalizes it.
        BOOL allow = [controller.value.delegate textField:controller.value
            shouldChangeCharactersInRange:NSMakeRange(0, 0) replacementString:cases[reason]];
        if ([reason isEqual:@"valueLines"] || [reason isEqual:@"valueControl"]) {
            require(!allow);
        } else {
            require(allow);
            controller.value.text = cases[reason];
            require([controller.value.text isEqual:cases[reason]]);
            [controller.value sendActionsForControlEvents:UIControlEventEditingChanged];
        }
        require(controller.request == 4 && controller.value.hasText && !controller.give.enabled);
        require(!controller.problem.hidden && [controller.problem.text isEqual:controller.sheet[@"words"][reason]]);
        [controller submit];
        require(controller.request == 4);
        [controller clear];
        require(!controller.give.enabled && controller.problem.hidden);
    }
    for (int event = 1; event <= 3; ++event) {
        report(-2 - event);
        marker = NSUUID.UUID.UUIDString;
        controller.request = event;
        controller.value.text = marker;
        [controller.value sendActionsForControlEvents:UIControlEventEditingChanged];
        require(controller.value.text.length > 0 && controller.give.enabled);
        if (event == 3) {
            [controller leave:nil];
            require(controller.cover.superview == controller.view);
            [controller returned:nil];
        } else {
            [controller submit];
            require(received == (event == 1));
        }
        require(controller.request == 0 && controller.value.text.length == 0);
        checkStorage();
        marker = nil;
    }
}
- (void)run {
    NSData *data = [NSData dataWithContentsOfURL:[NSBundle.mainBundle URLForResource:@"words" withExtension:@"json"]];
    NSDictionary *words = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    for (NSString *lang in @[@"en", @"ko"]) for (NSNumber *width in @[@320, @390]) {
        for (NSString *state in @[@"empty", @"dots", @"reason", @"once", @"until", @"check", @"review", @"until-long", @"until-answer", @"invalid", @"invalid-answer"]) {
            if ([state isEqual:@"check"] && width.intValue != 320) continue;
            dispatch_async(dispatch_get_main_queue(), ^{
                [self capture:state width:width language:lang words:words[lang]];
            });
        }
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        [self capture:@"storage" width:@390 language:@"en" words:words[@"en"]];
        NSUInteger before = backgroundEvents;
        [NSNotificationCenter.defaultCenter postNotificationName:UISceneWillDeactivateNotification object:nil];
        require(backgroundEvents == before + 1);
        report(0);
    });
}
@end

int main(int argc, char *argv[]) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, @"QAApp"); }
}
