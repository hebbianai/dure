/* Asks the data-protection keychain whether this program may use a keychain
 * access group, without writing anything: it looks up an item that never
 * exists, in that group. The release checks its provisioning profile with it
 * (scripts/check-macos-provisioning.mjs, #1441), and a maintainer runs an
 * ad-hoc copy against a signed release to see another program refused.
 *
 *   keychain-access-probe <access group>
 *
 * Prints `status=<OSStatus>` and exits 0 whatever the answer:
 *   -25300 (errSecItemNotFound)       the group is this program's to use;
 *   -34018 (errSecMissingEntitlement) it is not.
 * A program whose entitlements no profile authorizes never gets here: the
 * system stops it at launch. */
#include <CoreFoundation/CoreFoundation.h>
#include <Security/Security.h>
#include <stdio.h>

int main(int argc, char **argv) {
  if (argc != 2) {
    fprintf(stderr, "usage: keychain-access-probe <access group>\n");
    return 2;
  }
  CFStringRef group = CFStringCreateWithCString(NULL, argv[1], kCFStringEncodingUTF8);
  if (group == NULL) {
    fprintf(stderr, "the access group is not UTF-8\n");
    return 2;
  }
  CFMutableDictionaryRef query = CFDictionaryCreateMutable(
      NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
  CFDictionarySetValue(query, kSecClass, kSecClassGenericPassword);
  CFDictionarySetValue(query, kSecAttrService, CFSTR("io.hebbian.ade.keychain-access-probe"));
  CFDictionarySetValue(query, kSecAttrAccount, CFSTR("never-made"));
  CFDictionarySetValue(query, kSecAttrAccessGroup, group);
  CFDictionarySetValue(query, kSecUseDataProtectionKeychain, kCFBooleanTrue);
  CFDictionarySetValue(query, kSecMatchLimit, kSecMatchLimitOne);
  CFDictionarySetValue(query, kSecReturnAttributes, kCFBooleanTrue);
  CFTypeRef found = NULL;
  OSStatus status = SecItemCopyMatching(query, &found);
  printf("status=%d\n", (int)status);
  if (found != NULL) CFRelease(found);
  CFRelease(query);
  CFRelease(group);
  return 0;
}
