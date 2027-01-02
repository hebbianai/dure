// A group alone probes an absent item. On a disposable runner the caller
// can also test a temporary item, supplying the expected bytes on stdin.
#import <Foundation/Foundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <Security/Security.h>

static OSStatus probe(NSString *group, NSString *action, NSString *account, NSData *value) {
  LAContext *context = [LAContext new];
  context.interactionNotAllowed = YES;
  NSMutableDictionary *query = [@{
    (id)kSecClass: (id)kSecClassGenericPassword,
    (id)kSecAttrService: @"io.hebbian.ade.keychain-access-probe",
    (id)kSecAttrAccount: account,
    (id)kSecAttrAccessGroup: group,
    (id)kSecUseDataProtectionKeychain: @YES,
    (id)kSecAttrSynchronizable: @NO,
    (id)kSecUseAuthenticationContext: context,
  } mutableCopy];
  if ([action isEqualToString:@"add"]) {
    query[(id)kSecAttrAccessible] = (id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
    query[(id)kSecValueData] = value;
    return SecItemAdd((__bridge CFDictionaryRef)query, NULL);
  }
  if ([action isEqualToString:@"delete"]) {
    return SecItemDelete((__bridge CFDictionaryRef)query);
  }
  query[value ? (id)kSecReturnData : (id)kSecReturnAttributes] = @YES;
  CFTypeRef found = NULL;
  OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &found);
  id result = CFBridgingRelease(found);
  if (value && status == errSecSuccess) {
    puts([value isEqualToData:result] ? "same" : "different");
  }
  return status;
}

int main(int argc, char **argv) {
  @autoreleasepool {
    if (argc != 2 && argc != 4) return 2;
    NSString *account = @"never-made";
    NSString *action = @"read";
    NSData *value = nil;
    if (argc == 4) {
      NSDictionary *env = NSProcessInfo.processInfo.environment;
      if (![env[@"GITHUB_ACTIONS"] isEqual:@"true"] ||
          ![env[@"RUNNER_ENVIRONMENT"] isEqual:@"github-hosted"]) return 2;
      action = @(argv[2]);
      account = @(argv[3]);
      if (![[NSUUID alloc] initWithUUIDString:account]) return 2;
      value = [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFile];
      if (value.length != 32) return 2;
    }
    printf("status=%d\n", (int)probe(@(argv[1]), action, account, value));
    return 0;
  }
}
