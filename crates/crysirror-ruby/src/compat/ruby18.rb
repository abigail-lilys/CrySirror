# SPDX-License-Identifier: MPL-2.0
# Ruby 1.8 behaviour on top of the VM's byte strings (Dialect::Ruby18).

$KCODE = "NONE" unless $KCODE

class String
  include Enumerable

  alias __cr_aref []
  # `str[i]` is the byte value in 1.8.
  def [](*args)
    if args.size == 1 && args[0].is_a?(Integer)
      getbyte(args[0])
    else
      __cr_aref(*args)
    end
  end
  alias slice []

  alias __cr_append <<
  def <<(other)
    if other.is_a?(Integer)
      raise TypeError, "can't convert Fixnum into String" unless (0..255).include?(other)
      return __cr_append(other.chr)
    end
    __cr_append(other)
  end
  alias concat <<

  # 1.8 iterates lines and mixes in Enumerable over them.
  def each(sep = $/, &block)
    return to_enum(:each, sep) unless block
    each_line(sep, &block)
  end

  def to_a
    lines = []
    each_line { |l| lines << l }
    lines
  end

  def to_str
    self
  end

  # `$KCODE = "u"` prints UTF-8 text as it is.
  alias __cr_inspect inspect
  def inspect
    d = dup
    __cr_set_binary(d, false)
    d.__cr_inspect
  end
end

class Object
  # 1.8 wraps any object.
  def to_a
    [self]
  end

  def type
    self.class
  end

  def id
    object_id
  end
end

class NilClass
  def to_a
    []
  end
end

class Array
  def nitems
    count { |x| !x.nil? }
  end

  def indexes(*idx)
    idx.map { |i| self[i] }
  end
  alias indices indexes

  # 1.8 joins the elements.
  def to_s
    join
  end
end

class Hash
  def indexes(*keys)
    keys.map { |k| self[k] }
  end
  alias indices indexes

  def to_s
    to_a.join
  end

  # 1.8 answers an array of pairs.
  def select(&block)
    return to_enum(:select) unless block
    to_a.select { |k, v| block.call(k, v) }
  end
end

class Symbol
  def to_int
    object_id
  end
end

module Kernel
  # 1.8 names come back as strings.
  alias __cr_instance_variables instance_variables
  def instance_variables
    __cr_instance_variables.map { |s| s.to_s }
  end

  alias __cr_methods methods
  def methods(*a)
    __cr_methods(*a).map { |s| s.to_s }
  end
end

class Module
  alias __cr_instance_methods instance_methods
  def instance_methods(*a)
    __cr_instance_methods(*a).map { |s| s.to_s }
  end

  alias __cr_constants constants
  def constants(*a)
    __cr_constants(*a).map { |s| s.to_s }
  end
end

# 1.8 has no fibers. Enumerator's external iteration (zip over enumerables,
# next/peek) runs on them, so that class keeps its own reference.
if Object.const_defined?(:Fiber)
  Enumerator.const_set(:Fiber, Fiber) if defined?(Enumerator)
  Object.send(:remove_const, :Fiber)
end
