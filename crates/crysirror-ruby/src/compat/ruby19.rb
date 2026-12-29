# SPDX-License-Identifier: MPL-2.0
# Ruby 1.9 encodings: UTF-8 strings by default, binary strings marked by the VM, and any
# other encoding name kept with the string.

class EncodingError < StandardError; end

class Encoding
  class CompatibilityError < EncodingError; end
  class UndefinedConversionError < EncodingError; end
  class InvalidByteSequenceError < EncodingError; end
  class ConverterNotFoundError < EncodingError; end

  attr_reader :name
  def initialize(name, names = [], dummy = false)
    @name = name
    @names = [name] + names
    @dummy = dummy
  end
  def to_s
    @name
  end
  def inspect
    "#<Encoding:#{@name}>"
  end
  def names
    @names
  end
  def dummy?
    @dummy
  end
  def ascii_compatible?
    !(@name.start_with?("UTF-16") || @name.start_with?("UTF-32"))
  end
  def ==(other)
    other.is_a?(Encoding) && other.name == @name
  end

  LIST = []
  def self.__define(const, name, *aliases)
    enc = new(name, aliases)
    LIST << enc
    const_set(const, enc)
    aliases.each { |a| c = a.upcase.tr("-", "_"); const_set(c, enc) if c =~ /\A[A-Z][A-Z0-9_]*\z/ && !const_defined?(c) }
    enc
  end
  __define(:UTF_8, "UTF-8", "CP65001")
  __define(:ASCII_8BIT, "ASCII-8BIT", "BINARY")
  __define(:US_ASCII, "US-ASCII", "ASCII", "ANSI_X3.4-1968", "646")
  __define(:Shift_JIS, "Shift_JIS")
  __define(:Windows_31J, "Windows-31J", "CP932", "csWindows31J", "SJIS", "PCK")
  __define(:EUC_JP, "EUC-JP", "eucJP")
  __define(:ISO_2022_JP, "ISO-2022-JP", "ISO2022-JP")
  __define(:UTF_16LE, "UTF-16LE")
  __define(:UTF_16BE, "UTF-16BE", "UCS-2BE")
  __define(:UTF_32LE, "UTF-32LE", "UCS-4LE")
  __define(:ISO_8859_1, "ISO-8859-1", "ISO8859-1")
  __define(:Windows_1252, "Windows-1252", "CP1252")
  __define(:GBK, "GBK", "CP936")
  __define(:Big5, "Big5")
  __define(:EUC_KR, "EUC-KR", "eucKR")
  SJIS = Windows_31J
  CP932 = Windows_31J
  BINARY = ASCII_8BIT

  def self.list
    LIST.dup
  end
  def self.name_list
    LIST.map { |e| e.names }.flatten
  end
  def self.aliases
    h = {}
    LIST.each { |e| e.names[1..-1].each { |a| h[a] = e.name } }
    h
  end
  def self.find(name)
    return name if name.is_a?(Encoding)
    n = name.to_s.upcase
    return default_external if n == "EXTERNAL" || n == "LOCALE" || n == "FILESYSTEM"
    LIST.each { |e| return e if e.names.any? { |x| x.upcase == n } }
    raise ArgumentError, "unknown encoding name - #{name}"
  end
  @default_external = UTF_8
  @default_internal = nil
  class << self
    attr_accessor :default_external, :default_internal
  end
  def self.compatible?(a, b)
    ea = a.is_a?(Encoding) ? a : a.encoding
    eb = b.is_a?(Encoding) ? b : b.encoding
    return ea if ea == eb
    return ea if b.is_a?(String) && b.ascii_only?
    return eb if a.is_a?(String) && a.ascii_only?
    nil
  end
end

class String
  def encoding
    i = __cr_str_enc(self)
    return Encoding::LIST[i - 1] if i > 0
    __cr_binary?(self) ? Encoding::ASCII_8BIT : Encoding::UTF_8
  end

  def force_encoding(enc)
    enc = Encoding.find(enc)
    raise FrozenError, "can't modify frozen String" if frozen?
    __cr_set_binary(self, enc != Encoding::UTF_8)
    __cr_str_enc(self, (enc == Encoding::UTF_8 || enc == Encoding::ASCII_8BIT) ? 0 : Encoding::LIST.index(enc) + 1)
    self
  end

  def b
    dup.force_encoding(Encoding::ASCII_8BIT)
  end

  def valid_encoding?
    __cr_valid_encoding(self, encoding.name)
  end

  def ascii_only?
    bytes.all? { |c| c < 128 }
  end

  def encode(*args)
    opts = args.last.is_a?(Hash) ? args.pop : {}
    to = args[0] ? Encoding.find(args[0]) : (Encoding.default_internal || Encoding::UTF_8)
    from = args[1] ? Encoding.find(args[1]) : encoding
    invalid = opts[:invalid] == :replace
    undef_ = opts[:undef] == :replace
    rep = opts[:replace]
    status, value = __cr_transcode(self, from.name, to.name, invalid, undef_, rep)
    case status
    when 0
      value.force_encoding(to)
    when 1
      raise Encoding::InvalidByteSequenceError, value
    when 2
      raise Encoding::UndefinedConversionError, value
    else
      raise Encoding::ConverterNotFoundError, value
    end
  end

  def encode!(*args)
    r = encode(*args)
    replace(r)
    force_encoding(r.encoding)
  end

  def unpack1(fmt)
    unpack(fmt)[0]
  end
end

class Symbol
  def encoding
    to_s.ascii_only? ? Encoding::US_ASCII : Encoding::UTF_8
  end
end

class IO
  def set_encoding(*a)
    self
  end
end if defined?(IO)
