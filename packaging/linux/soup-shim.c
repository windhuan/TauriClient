/* libsoup 3 中有、libsoup 2.4 中没有的函数。其余用到的函数两个版本同名且兼容。 */
#include <libsoup/soup.h>

SoupMessageHeaders *soup_message_headers_ref(SoupMessageHeaders *headers) {
  return g_boxed_copy(SOUP_TYPE_MESSAGE_HEADERS, headers);
}

void soup_message_headers_unref(SoupMessageHeaders *headers) {
  soup_message_headers_free(headers);
}
